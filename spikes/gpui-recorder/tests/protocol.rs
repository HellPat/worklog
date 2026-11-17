//! Protocol rejection and filesystem safety, using private sockets only.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    io::BufReader,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    thread,
};
use team_up_gpui_spike::host::{
    protocol::{self, Durable},
    storage::Outbox,
};

#[test]
fn rpc_rejects_unserializable_parameters_before_connecting() -> Result<()> {
    struct InvalidParams;
    impl serde::Serialize for InvalidParams {
        fn serialize<S: serde::Serializer>(&self, _: S) -> std::result::Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom(
                "canned parameter serialization failure",
            ))
        }
    }
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("unused.sock");
    let listener = protocol::listen(&path)?;
    listener.set_nonblocking(true)?;
    let result = std::panic::catch_unwind(|| protocol::call::<Value>(&path, "test", InvalidParams));
    let error = result
        .expect("Invalid RPC parameters must not panic")
        .unwrap_err();
    assert!(error.is::<serde_json::Error>());
    assert!(
        error
            .to_string()
            .contains("canned parameter serialization failure")
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    Ok(())
}

#[test]
fn oversized_rpc_requests_fail_before_writing_a_partial_request() -> Result<()> {
    use std::io::Read;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("oversized.sock");
    let listener = protocol::listen(&path)?;
    let params = json!({"payload":"x".repeat(protocol::MAX_FRAME)});
    let error = protocol::call::<Value>(&path, "test", params).unwrap_err();
    assert_eq!(error.to_string(), "Protocol frame exceeds limit");
    let (mut connection, _) = listener.accept().context("Accept rejected oversized RPC")?;
    connection
        .set_nonblocking(true)
        .context("Inspect rejected RPC without blocking")?;
    let mut bytes = [0; 1];
    assert_eq!(
        connection
            .read(&mut bytes)
            .context("Read rejected RPC bytes")?,
        0,
        "Oversized request leaked bytes before rejection"
    );
    Ok(())
}

#[test]
fn the_frame_limit_includes_the_newline_and_oversized_frames_are_rejected_before_parsing()
-> Result<()> {
    let value = Value::String("x".repeat(protocol::MAX_FRAME - 3));
    let mut bytes = vec![];
    protocol::write_frame(&mut bytes, &value)?;
    assert_eq!(bytes.len(), protocol::MAX_FRAME);
    assert_eq!(
        protocol::read_frame(&mut std::io::Cursor::new(&bytes))?,
        Some(value)
    );
    // One additional JSON character crosses the limit even though this is
    // otherwise a complete, syntactically valid frame.
    bytes.insert(1, b'x');
    assert_eq!(
        protocol::read_frame(&mut std::io::Cursor::new(&bytes))
            .unwrap_err()
            .to_string(),
        "Protocol frame exceeds limit"
    );
    let value = Value::String("x".repeat(protocol::MAX_FRAME - 2));
    let mut output = vec![];
    assert_eq!(
        protocol::write_frame(&mut output, &value)
            .unwrap_err()
            .to_string(),
        "Protocol frame exceeds limit"
    );
    assert!(
        output.is_empty(),
        "An oversized frame was partially written"
    );
    Ok(())
}

#[test]
fn frame_io_failures_preserve_the_error_and_never_accept_a_partial_frame() -> Result<()> {
    use std::io::{self, Read, Write};
    struct ReadFailure;
    impl Read for ReadFailure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "canned reset",
            ))
        }
    }
    for prefix in [b"".as_slice(), b"{\"jsonrpc\":\"2.0\""] {
        let mut input = BufReader::new(io::Cursor::new(prefix).chain(ReadFailure));
        let error = protocol::read_frame(&mut input).unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::ConnectionReset
        );
    }

    struct WriteFailure {
        bytes: Vec<u8>,
        remaining: usize,
        flushes: usize,
    }
    impl Write for WriteFailure {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.remaining == 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "canned pipe"));
            }
            let count = bytes.len().min(self.remaining);
            self.bytes.extend_from_slice(&bytes[..count]);
            self.remaining -= count;
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            Err(io::Error::new(io::ErrorKind::TimedOut, "canned flush"))
        }
    }
    let value = json!({"text":"Unicode 🐝 and a\nnewline"});
    let mut expected = serde_json::to_vec(&value)?;
    expected.push(b'\n');
    for capacity in [0, 7, expected.len()] {
        let mut output = WriteFailure {
            bytes: vec![],
            remaining: capacity,
            flushes: 0,
        };
        let error = protocol::write_frame(&mut output, &value).unwrap_err();
        assert_eq!(output.bytes, expected[..capacity]);
        let complete = capacity == expected.len();
        assert_eq!(output.flushes, usize::from(complete));
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            if complete {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::BrokenPipe
            }
        );
    }
    Ok(())
}

#[test]
fn serving_empty_frames_notifications_invalid_requests_and_handler_errors_is_explicit() -> Result<()>
{
    for (request, expected_code) in [
        (json!({"id":7,"method":"invalid"}), Some(-32600)),
        (
            json!({"jsonrpc":"2.0","id":7,"method":"fail","params":{}}),
            Some(-32000),
        ),
        (json!({"jsonrpc":"2.0","method":"notify","params":{}}), None),
    ] {
        let (mut client, server) = UnixStream::pair()?;
        let task = thread::spawn(move || {
            protocol::serve_connection(server, |_, _| anyhow::bail!("Expected fixture rejection"))
        });
        protocol::write_frame(&mut client, &request).context("Write fixture request")?;
        let response =
            protocol::read_frame(&mut BufReader::new(client)).context("Read fixture response")?;
        task.join()
            .map_err(|_| anyhow::anyhow!("Server panicked"))?
            .context("Serve fixture request")?;
        if let Some(code) = expected_code {
            let reply = response.context("Missing rejection")?;
            assert_eq!(reply["error"]["code"], code);
            assert_eq!(reply["id"], 7);
        } else {
            assert!(response.is_none());
        }
    }
    let (client, server) = UnixStream::pair()?;
    client.shutdown(std::net::Shutdown::Write)?;
    protocol::serve_connection(server, |_, _| {
        anyhow::bail!("Empty connection must not call handler")
    })
    .context("Serve already closed connection")?;
    Ok(())
}
#[test]
fn binding_preserves_non_socket_files_and_active_endpoints_but_recovers_stale_sockets() -> Result<()>
{
    assert!(protocol::listen(std::path::Path::new("")).is_err());
    let d = tempfile::tempdir()?;
    let path = d.path().join("control.sock");
    std::fs::write(&path, "Important existing data")?;
    assert!(protocol::listen(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path)?, "Important existing data");
    std::fs::remove_file(&path)?;
    let listener = protocol::listen(&path)?;
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    assert!(protocol::listen(&path).is_err());
    drop(listener);
    let _replacement = protocol::listen(&path)?;
    Ok(())
}
#[test]
fn client_rejects_wrong_ids_invalid_versions_missing_responses_and_error_objects() -> Result<()> {
    let d = tempfile::tempdir()?;
    for (index, response) in [
        Some(json!({"jsonrpc":"2.0","id":2,"result":true})),
        Some(json!({"jsonrpc":"1.0","id":1,"result":true})),
        Some(json!({"jsonrpc":"2.0","id":1,"error":{}})),
        Some(json!({"jsonrpc":"2.0","id":1,"result":["not a boolean"]})),
        Some(json!({"jsonrpc":"2.0","id":1})),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let path = d.path().join(format!("case{index}.sock"));
        let listener = protocol::listen(&path)?;
        let task = thread::spawn(move || -> Result<()> {
            let (mut socket, _) = listener.accept()?;
            let _ = protocol::read_frame(&mut BufReader::new(socket.try_clone()?))?;
            if let Some(response) = response {
                protocol::write_frame(&mut socket, &response)?;
            }
            Ok(())
        });
        assert!(protocol::call::<bool>(&path, "test", json!({})).is_err());
        task.join()
            .map_err(|_| anyhow::anyhow!("Fixture server panicked"))??;
    }
    Ok(())
}
#[test]
fn outbox_retains_data_until_a_commit_is_acknowledged_and_rejects_corrupted_files() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("storage.sock");
    let queue = d.path().join("outbox");
    let outbox = Outbox::new(queue.clone(), path.clone())?;
    assert!(!outbox.pending());
    assert!(!outbox.flush_one()?);
    outbox.enqueue(&Durable::Comment {
        id: "stable-id".into(),
        time: 1000,
        body: "Keep this".into(),
    })?;
    let listener = protocol::listen(&path)?;
    let task = thread::spawn(move || -> Result<()> {
        let (socket, _) = listener.accept()?;
        protocol::serve_connection(socket, |_, _| Ok(json!({"committed":false})))?;
        Ok(())
    });
    assert!(outbox.flush_one().is_err());
    assert!(outbox.pending());
    task.join()
        .map_err(|_| anyhow::anyhow!("Fixture server panicked"))??;
    let event = std::fs::read_dir(&queue)?
        .next()
        .context("No pending data")??
        .path();
    std::fs::write(event, "corrupt")?;
    assert!(outbox.flush_one().is_err());
    assert!(outbox.pending());
    std::fs::remove_dir_all(&queue)?;
    assert!(!outbox.pending());
    assert!(outbox.flush_one().is_err());
    Ok(())
}

#[test]
fn accepted_nonblocking_sockets_handle_fragmented_requests_and_large_replies() -> Result<()> {
    use std::{io::Write, time::Duration};
    let d = tempfile::tempdir()?;
    let path = d.path().join("fragments.sock");
    let listener = protocol::listen(&path)?;
    listener.set_nonblocking(true)?;
    let mut client = UnixStream::connect(&path)?;
    client.set_read_timeout(Some(Duration::from_secs(3)))?;
    let (server, _) = listener.accept()?;
    let task = thread::spawn(move || {
        protocol::serve_connection(server, |_, _| Ok(json!("x".repeat(1_000_000))))
    });
    client.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,")?;
    thread::sleep(Duration::from_millis(30));
    client.write_all(b"\"method\":\"large\",\"params\":{}}\n")?;
    let response = protocol::read_frame(&mut BufReader::new(client))?.context("Missing reply")?;
    assert_eq!(response["result"].as_str().map(str::len), Some(1_000_000));
    task.join()
        .map_err(|_| anyhow::anyhow!("Server panicked"))??;
    Ok(())
}
