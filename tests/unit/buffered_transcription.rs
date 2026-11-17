//! Exercise real PCM/WAV mapping and command construction with canned engines.
use super::*;
use std::os::unix::process::ExitStatusExt;

fn scripted_websocket(
    script: impl FnOnce(WebSocket<TcpStream>) -> Result<()> + Send + 'static,
) -> Result<(u16, thread::JoinHandle<Result<()>>)> {
    scripted_sessions(vec![Box::new(script)])
}
fn scripted_sessions(
    scripts: Vec<Box<dyn FnOnce(WebSocket<TcpStream>) -> Result<()> + Send>>,
) -> Result<(u16, thread::JoinHandle<Result<()>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let worker = thread::spawn(move || {
        for script in scripts {
            let until = Instant::now() + Duration::from_secs(3);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        anyhow::ensure!(Instant::now() < until, "Missing speech client");
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            stream.set_write_timeout(Some(Duration::from_secs(3)))?;
            let mut socket = tungstenite::accept(stream)?;
            let Message::Text(request) = socket.read()? else {
                anyhow::bail!("Missing session configuration");
            };
            let request: Value = serde_json::from_str(&request)?;
            assert_eq!(request["type"], "session.update");
            assert_eq!(request["session"]["sample_rate"], 16000);
            assert_eq!(request["session"]["word_timestamps"], true);
            assert_eq!(request["session"]["endpointing_ms"], 1500);
            script(socket)?;
        }
        Ok(())
    });
    Ok((port, worker))
}

fn initialization_failures() -> [(Message, &'static str); 5] {
    [
        (
            Message::Text(
                json!({"type":"error","message":"engine unavailable"})
                    .to_string()
                    .into(),
            ),
            "engine unavailable",
        ),
        (
            Message::Text(
                json!({"type":"error","error":{"message":"nested engine failure"}})
                    .to_string()
                    .into(),
            ),
            "nested engine failure",
        ),
        (
            Message::Text(json!({"type":"error","code":42}).to_string().into()),
            "42",
        ),
        (Message::Text("invalid json".into()), "expected value"),
        (Message::Close(None), "closed during initialization"),
    ]
}

#[test]
fn websocket_initialization_reports_rejected_malformed_closed_and_unconfirmed_sessions()
-> Result<()> {
    for (message, expected) in initialization_failures() {
        let (port, worker) = scripted_websocket(move |mut socket| {
            socket.send(message)?;
            Ok(())
        })?;
        let error = connect_with_timeout(port, Duration::from_secs(2)).unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        worker.join().expect("Scripted socket panicked")?;
    }
    let (release, wait) = mpsc::channel();
    let (port, worker) = scripted_websocket(move |mut socket| {
        socket.send(Message::Binary(vec![1, 2, 3].into()))?;
        socket.send(Message::Text(
            json!({"type":"session.created"}).to_string().into(),
        ))?;
        wait.recv_timeout(Duration::from_secs(3))?;
        Ok(())
    })?;
    assert!(
        connect_with_timeout(port, Duration::from_millis(40))
            .unwrap_err()
            .to_string()
            .contains("did not confirm")
    );
    release.send(())?;
    worker.join().expect("Scripted socket panicked")?;
    let absent = TcpListener::bind("127.0.0.1:0")?;
    let port = absent.local_addr()?.port();
    drop(absent);
    assert!(connect_with_timeout(port, Duration::ZERO).is_err());
    Ok(())
}

#[test]
fn final_events_keep_monotonic_audio_progress_and_fallback_timestamps() -> Result<()> {
    let (port, worker) = scripted_websocket(|mut socket| {
        for value in [
            json!({"type":"session.updated"}),
            json!({"type":"conversation.item.input_audio_transcription.delta","delta":""}),
            json!({"type":"audio.completed","transcript":"  ","audio_processed":-1}),
            json!({"type":"audio.completed","text":"  first sentence  ","audio_processed":2.0,"words":[{"start":0.5,"end":2.0}]}),
            json!({"type":"audio.completed","text":"second sentence","audio_processed":1.0}),
            json!({"type":"input_audio_buffer.committed"}),
        ] {
            socket.send(Message::Text(value.to_string().into()))?;
        }
        Ok(())
    })?;
    let mut socket = connect_with_timeout(port, Duration::from_secs(2))?;
    let started = Utc::now() - ChronoDuration::seconds(5);
    let (tx, rx) = mpsc::channel();
    let mut last = 0.;
    let mut finalized = 0.;
    assert!(drain_until(
        &mut socket,
        &tx,
        "system audio",
        started,
        &mut last,
        &mut finalized,
        None
    )?);
    assert_eq!(
        finalized, 2.,
        "An older completion moved acknowledged audio backwards"
    );
    let events = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(events.len(), 2, "Empty results produced timeline entries");
    let AudioEvent::Transcript(first) = &events[0] else {
        panic!("Missing first sentence")
    };
    let AudioEvent::Transcript(second) = &events[1] else {
        panic!("Missing second sentence")
    };
    assert_eq!(first.source, "system audio");
    assert_eq!(first.text, "first sentence");
    assert_eq!(first.start, started + ChronoDuration::milliseconds(500));
    assert_eq!(first.end, started + ChronoDuration::seconds(2));
    assert_eq!(second.start, first.end);
    assert!(second.end >= started + ChronoDuration::seconds(5));
    assert!(second.end <= Utc::now());
    worker.join().expect("Scripted socket panicked")?;
    Ok(())
}

#[test]
fn live_decoder_reports_engine_errors_bad_frames_closed_peers_and_lost_consumers() -> Result<()> {
    for (message, expected) in [
        (
            Message::Text(
                json!({"type":"error","message":"speech failed"})
                    .to_string()
                    .into(),
            ),
            "speech failed",
        ),
        (
            Message::Text(
                json!({"type":"error","error":{"message":"nested speech failure"}})
                    .to_string()
                    .into(),
            ),
            "nested speech failure",
        ),
        (
            Message::Text(json!({"type":"error","code":17}).to_string().into()),
            "17",
        ),
        (Message::Text("invalid json".into()), "expected value"),
        (Message::Close(None), "Connection closed"),
        (
            Message::Text(
                json!({"type":"audio.completed","text":"unconsumed"})
                    .to_string()
                    .into(),
            ),
            "closed channel",
        ),
    ] {
        let (port, worker) = scripted_websocket(move |mut socket| {
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            socket.send(message)?;
            Ok(())
        })?;
        let mut socket = connect_with_timeout(port, Duration::from_secs(2))?;
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let error = drain_until(
            &mut socket,
            &tx,
            "microphone",
            Utc::now(),
            &mut 0.,
            &mut 0.,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        worker.join().expect("Scripted socket panicked")?;
    }
    Ok(())
}

fn reply(code: i32, stdout: &[u8], stderr: &[u8]) -> std::process::Output {
    std::process::Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: stdout.to_vec(),
        stderr: stderr.to_vec(),
    }
}

#[test]
fn readiness_retries_invalid_or_unsuccessful_replies_and_honors_its_deadline() -> Result<()> {
    for success in [br#"{"ready":true}"#.as_slice(), br#"{"status":"ok"}"#] {
        let time = canned::Clock::default();
        let mut calls = 0;
        wait_for_http_ready_with(2468, &time, |command| {
            assert_eq!(command.get_program(), "/usr/bin/curl");
            let args = command
                .get_args()
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>();
            assert!(args.ends_with(&["2".into(), "http://127.0.0.1:2468/ready".into()]));
            calls += 1;
            Ok(match calls {
                1 => reply(1, success, b"not listening"),
                2 => reply(0, b"not json", b""),
                3 => reply(0, br#"{"ready":false}"#, b""),
                _ => reply(0, success, b""),
            })
        })?;
        assert_eq!(calls, 4);
        assert_eq!(time.elapsed(), Duration::from_millis(600));
    }
    let time = canned::Clock::default();
    let mut calls = 0;
    let error = wait_for_http_ready_with(0, &time, |_| {
        calls += 1;
        Ok(reply(1, b"", b"model unavailable"))
    })
    .unwrap_err();
    assert_eq!(calls, 451);
    assert_eq!(time.elapsed(), Duration::from_secs(90));
    assert!(error.to_string().contains("model unavailable"));
    assert!(
        wait_for_http_ready_with(0, &time, |_| Err(std::io::Error::other(
            "cannot launch curl"
        )))
        .unwrap_err()
        .to_string()
        .contains("cannot launch curl")
    );
    Ok(())
}

#[test]
fn buffered_engines_receive_pcm_wav_and_return_timestamped_trimmed_segments() -> Result<()> {
    for model in [ModelChoice::Whisper, ModelChoice::Parakeet] {
        let (tx, rx) = mpsc::channel();
        let samples = [0i16, -32768, 32767, 1200].repeat(4000);
        let mut bytes = samples
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect::<Vec<_>>();
        let mut offset = 2.5;
        let started = Utc::now();
        let mut temporary_input = PathBuf::new();
        buffered_chunk_with(
            model,
            2468,
            &mut bytes,
            &mut offset,
            &tx,
            "system_audio",
            started,
            |command| {
                let args = command
                    .get_args()
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                temporary_input = if model == ModelChoice::Parakeet {
                    assert_eq!(command.get_program(), "/usr/bin/curl");
                    assert!(args.contains(&"http://127.0.0.1:2468/v1/audio/transcriptions".into()));
                    assert!(args.contains(&"response_format=json".into()));
                    PathBuf::from(args.last().unwrap().strip_prefix("file=@").unwrap())
                } else {
                    assert_eq!(command.get_program(), "/opt/homebrew/bin/whisper-cli");
                    assert_eq!(args[0], "-m");
                    assert!(args[1].ends_with(ModelChoice::Whisper.model_file()));
                    assert_eq!(args[2], "-f");
                    assert_eq!(&args[4..], ["-l", "auto", "-nt", "-np"]);
                    PathBuf::from(&args[3])
                };
                let mut wav = hound::WavReader::open(&temporary_input).unwrap();
                assert_eq!(wav.spec().sample_rate, 16000);
                assert_eq!(wav.spec().channels, 1);
                assert_eq!(wav.spec().bits_per_sample, 16);
                assert_eq!(
                    wav.samples::<i16>()
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .unwrap(),
                    samples
                );
                Ok(reply(
                    0,
                    if model == ModelChoice::Parakeet {
                        br#"{"text":"  Bonjour monde  "}"#
                    } else {
                        b"  Bonjour monde\n"
                    },
                    b"",
                ))
            },
        )?;
        assert!(
            !temporary_input.exists(),
            "Chunk audio must be removed after inference"
        );
        assert!(bytes.is_empty());
        assert_eq!(offset, 3.5);
        let AudioEvent::Transcript(segment) = rx.try_recv()? else {
            panic!("Missing final transcript")
        };
        assert_eq!(segment.text, "Bonjour monde");
        assert_eq!(segment.source, "system_audio");
        assert_eq!(segment.start, started + ChronoDuration::milliseconds(2500));
        assert_eq!(segment.end, started + ChronoDuration::milliseconds(3500));
        assert!(rx.try_recv().is_err());
    }
    Ok(())
}

#[test]
fn buffered_failures_preserve_unacknowledged_audio_and_offset() {
    for (model, output, expected) in [
        (
            ModelChoice::Parakeet,
            reply(1, b"bad request", b"engine failed"),
            "bad request engine failed",
        ),
        (
            ModelChoice::Parakeet,
            reply(0, b"not json", b""),
            "Invalid Parakeet",
        ),
        (
            ModelChoice::Parakeet,
            reply(0, br#"{"text":42}"#, b""),
            "no transcript field",
        ),
        (
            ModelChoice::Whisper,
            reply(1, b"", b"missing model"),
            "missing model",
        ),
        (ModelChoice::Whisper, reply(0, &[255], b""), "invalid utf-8"),
    ] {
        let (tx, rx) = mpsc::channel();
        let original = vec![1, 2, 3, 4];
        let mut bytes = original.clone();
        let mut offset = 7.;
        let mut output = Some(output);
        let error = buffered_chunk_with(
            model,
            0,
            &mut bytes,
            &mut offset,
            &tx,
            "microphone",
            Utc::now(),
            |_| Ok(output.take().unwrap()),
        )
        .unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
        assert_eq!(bytes, original);
        assert_eq!(offset, 7.);
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn empty_or_silent_buffer_does_not_invent_a_transcript_and_failed_delivery_keeps_audio()
-> Result<()> {
    let (tx, rx) = mpsc::channel();
    let mut bytes = vec![];
    let mut offset = 4.;
    buffered_chunk_with(
        ModelChoice::Whisper,
        0,
        &mut bytes,
        &mut offset,
        &tx,
        "microphone",
        Utc::now(),
        |_| panic!("Empty audio launched inference"),
    )?;
    assert_eq!(offset, 4.);
    for model in [ModelChoice::Whisper, ModelChoice::Parakeet] {
        bytes = vec![0; 32000];
        buffered_chunk_with(
            model,
            0,
            &mut bytes,
            &mut offset,
            &tx,
            "microphone",
            Utc::now(),
            |_| {
                Ok(reply(
                    0,
                    if model == ModelChoice::Whisper {
                        b" \n"
                    } else {
                        br#"{"text":" "}"#
                    },
                    b"",
                ))
            },
        )?;
        assert!(bytes.is_empty());
        assert!(rx.try_recv().is_err());
    }
    assert_eq!(offset, 6.);
    drop(rx);
    bytes = vec![0; 32000];
    assert!(
        buffered_chunk_with(
            ModelChoice::Whisper,
            0,
            &mut bytes,
            &mut offset,
            &tx,
            "microphone",
            Utc::now(),
            |_| Ok(reply(0, b"words", b""))
        )
        .is_err()
    );
    assert_eq!(bytes.len(), 32000);
    assert_eq!(offset, 6.);
    assert!(
        buffered_chunk_with(
            ModelChoice::Whisper,
            0,
            &mut bytes,
            &mut offset,
            &tx,
            "microphone",
            Utc::now(),
            |_| Err(std::io::Error::other("engine absent"))
        )
        .unwrap_err()
        .to_string()
        .contains("engine absent")
    );
    Ok(())
}

#[test]
fn wav_fixture_streams_levels_and_final_text_but_rejects_other_formats() -> Result<()> {
    let server = canned_speech::Server::start()?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fixture.wav");
    let (tx, rx) = mpsc::channel();
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..4800 {
        writer.write_sample(8000i16)?;
    }
    writer.finalize()?;
    let levels = Arc::new(Levels::default());
    stream_wav_with_levels(
        server.port,
        &path,
        ModelChoice::Nemotron,
        tx.clone(),
        Some(levels),
    )?;
    let events = rx.try_iter().collect::<Vec<_>>();
    assert!(matches!(events.first(), Some(AudioEvent::Ready)));
    assert!(events.iter().any(|event| matches!(event, AudioEvent::Transcript(s) if s.text == "Canned final sentence" && s.end > s.start)));
    assert!(server.bytes.load(Ordering::Relaxed) > 0);
    // Both convenience entry points use the same reader and reject missing files.
    assert!(stream_wav(server.port, &dir.path().join("missing"), tx.clone()).is_err());
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    writer.write_sample(0.25f32)?;
    writer.finalize()?;
    assert!(
        stream_wav_with_model(server.port, &path, ModelChoice::Nemotron, tx)
            .unwrap_err()
            .to_string()
            .contains("PCM16")
    );
    Ok(())
}

#[test]
fn parakeet_chunks_and_finalizes_through_the_real_http_adapter() -> Result<()> {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let worker = thread::spawn(move || -> Result<Vec<String>> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut requests = vec![];
        while requests.len() < 3 {
            let mut socket = match listener.accept() {
                Ok((socket, _)) => socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    anyhow::ensure!(Instant::now() < deadline, "Missing HTTP inference request");
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            socket.set_nonblocking(false)?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut data = vec![];
            let headers_end = loop {
                let mut byte = [0];
                socket.read_exact(&mut byte)?;
                data.push(byte[0]);
                if data.ends_with(b"\r\n\r\n") {
                    break data.len();
                }
                anyhow::ensure!(data.len() < 8192, "HTTP header budget exceeded");
            };
            let headers = String::from_utf8(data)?;
            let length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            assert!(headers_end > 0);
            let mut body = vec![0; length];
            socket.read_exact(&mut body)?;
            let response = if requests.is_empty() {
                assert!(headers.starts_with("GET /ready "));
                br#"{"ready":true}"#.as_slice()
            } else {
                assert!(headers.starts_with("POST /v1/audio/transcriptions "));
                assert!(body.windows(4).any(|w| w == b"RIFF"));
                br#"{"text":"Bonjour"}"#.as_slice()
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.len()
            )?;
            socket.write_all(response)?;
            requests.push(headers);
        }
        Ok(requests)
    });
    let (tx, rx) = mpsc::channel();
    let started = Utc::now();
    let mut recognizer = Recognizer::new(port, ModelChoice::Parakeet)?;
    recognizer.push(vec![0; 12 * 32000 - 2], &tx, "microphone", started)?;
    assert!(
        rx.try_recv().is_err(),
        "A chunk finalized before its duration threshold"
    );
    recognizer.push(vec![0; 2], &tx, "microphone", started)?;
    let AudioEvent::Transcript(first) = rx.try_recv()? else {
        panic!("Missing first chunk")
    };
    assert_eq!(first.start, started);
    assert_eq!(first.end, started + ChronoDuration::seconds(12));
    let mut last = 0.;
    recognizer.poll(&tx, "microphone", started, &mut last)?;
    recognizer.checkpoint(&tx, "microphone", started, &mut last)?;
    assert!(rx.try_recv().is_err());
    recognizer.push(vec![0; 3200], &tx, "microphone", started)?;
    recognizer.finish(&tx, "microphone", started, &mut last)?;
    let AudioEvent::Transcript(final_chunk) = rx.try_recv()? else {
        panic!("Missing final chunk")
    };
    assert_eq!(final_chunk.start, first.end);
    assert_eq!(
        final_chunk.end,
        started + ChronoDuration::milliseconds(12100)
    );
    assert_eq!(final_chunk.text, "Bonjour");
    assert_eq!(
        worker.join().expect("Canned HTTP server panicked")?.len(),
        3
    );
    Ok(())
}

#[test]
fn failed_reconnection_keeps_unfinished_audio_and_reports_a_recoverable_connection_state()
-> Result<()> {
    let server = canned_speech::Server::start()?;
    let Recognizer::Nemotron(mut live) = Recognizer::new(server.port, ModelChoice::Nemotron)?
    else {
        anyhow::bail!("Expected streaming recognizer");
    };
    drop(server);
    live.frames = 16000;
    live.replay = vec![7; 32000];
    live.last_end = 0.25;
    let (tx, rx) = mpsc::channel();
    let time = canned::Clock::default();
    let attempts = std::cell::Cell::new(0);
    let live_port = live.port;
    let error = live
        .recover_with(
            FinalAudioTimeout.into(),
            &tx,
            "microphone",
            &time,
            |port, timeout| {
                assert_eq!(port, live_port);
                assert_eq!(timeout, Duration::from_secs(5));
                attempts.set(attempts.get() + 1);
                anyhow::bail!("Connection refused")
            },
        )
        .unwrap_err();
    assert_eq!(attempts.get(), 3);
    assert_eq!(time.elapsed(), Duration::from_millis(600));
    assert!(
        error
            .to_string()
            .contains("Transcription reconnect failed; original audio is retained")
    );
    assert_eq!(live.offset, 0.25);
    assert_eq!(live.frames, 12000);
    assert_eq!(live.replay, vec![7; 24000]);
    assert!(
        matches!(rx.try_recv()?,AudioEvent::TranscriptionConnection{source,recovering:true} if source=="microphone")
    );
    assert!(
        rx.try_recv().is_err(),
        "Failed reconnection was presented as recovered"
    );
    let before = live.replay.clone();
    let error = live
        .recover(anyhow::anyhow!("Invalid model output"), &tx, "microphone")
        .unwrap_err();
    assert_eq!(error.to_string(), "Invalid model output");
    assert_eq!(live.replay, before);
    assert!(rx.try_recv().is_err());
    drop(rx);
    assert!(
        live.recover(FinalAudioTimeout.into(), &tx, "microphone")
            .is_err()
    );
    assert_eq!(
        live.replay, before,
        "A lost event consumer consumed pending audio"
    );
    Ok(())
}

#[test]
fn timeout_diagnostics_and_transport_classification_preserve_the_root_cause() {
    assert_eq!(
        FinalAudioTimeout.to_string(),
        "Speech runtime timed out waiting for the final utterance"
    );
    for error in [
        tungstenite::Error::AlreadyClosed,
        tungstenite::Error::ConnectionClosed,
        tungstenite::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "peer reset",
        )),
        tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ),
    ] {
        assert!(transient_transport_error(
            &anyhow::Error::new(error).context("While transcribing")
        ));
    }
    assert!(!transient_transport_error(&anyhow::Error::new(
        tungstenite::Error::Protocol(tungstenite::error::ProtocolError::SendAfterClosing)
    )));
    assert!(!transient_transport_error(&anyhow::anyhow!(
        "Malformed model output"
    )));
}

#[test]
fn automatic_silence_checkpoint_emits_the_completed_passage_and_rebases_the_next_one() -> Result<()>
{
    let server = canned_speech::Server::start()?;
    let mut recognizer = Recognizer::new(server.port, ModelChoice::Nemotron)?;
    let (tx, rx) = mpsc::channel();
    let start = Utc::now();
    recognizer.push(1000i16.to_le_bytes().repeat(2400), &tx, "microphone", start)?;
    recognizer.push(vec![0; 32000 * 2], &tx, "microphone", start)?;
    let Recognizer::Nemotron(live) = &recognizer else {
        bail!("Expected streaming engine");
    };
    assert_eq!(live.frames, 0);
    assert!(live.replay.is_empty());
    assert!((live.offset - 2.15).abs() < 0.0001);
    let completed = rx
        .try_iter()
        .filter_map(|event| {
            if let AudioEvent::Transcript(segment) = event {
                Some(segment)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].text, "Canned final sentence");
    assert_eq!(completed[0].start, start);
    assert_eq!(completed[0].end, start + ChronoDuration::milliseconds(2150));
    Ok(())
}

#[test]
fn a_closed_client_write_keeps_its_unacknowledged_audio_and_returns_the_protocol_error()
-> Result<()> {
    let server = canned_speech::Server::start()?;
    let mut recognizer = Recognizer::new(server.port, ModelChoice::Nemotron)?;
    let Recognizer::Nemotron(live) = &mut recognizer else {
        bail!("Expected streaming engine");
    };
    live.socket.close(None)?;
    let (tx, rx) = mpsc::channel();
    let bytes = 1000i16.to_le_bytes().repeat(1600);
    assert!(
        recognizer
            .push(bytes.clone(), &tx, "microphone", Utc::now())
            .is_err()
    );
    let Recognizer::Nemotron(live) = &recognizer else {
        unreachable!()
    };
    assert_eq!(live.frames, 1600);
    assert_eq!(live.replay, bytes);
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[test]
fn fatal_engine_error_during_finalization_does_not_retry_or_consume_unfinished_audio() -> Result<()>
{
    let (done, wait) = mpsc::channel();
    let (port, worker) = scripted_websocket(move |mut socket| {
        socket.send(Message::Text(
            json!({"type":"session.updated"}).to_string().into(),
        ))?;
        loop {
            if let Message::Text(text) = socket.read()? {
                let request: Value = serde_json::from_str(&text)?;
                if request["type"] == "input_audio_buffer.commit" {
                    socket.send(Message::Text(
                        json!({"type":"error","message":"Canned transcription failure"})
                            .to_string()
                            .into(),
                    ))?;
                    wait.recv_timeout(Duration::from_secs(2))?;
                    return Ok(());
                }
            }
        }
    })?;
    let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
    let (tx, rx) = mpsc::channel();
    let start = Utc::now();
    let bytes = 1000i16.to_le_bytes().repeat(320);
    recognizer.push(bytes.clone(), &tx, "microphone", start)?;
    let error = recognizer
        .finish(&tx, "microphone", start, &mut 0.)
        .unwrap_err();
    assert!(
        error.to_string().contains("Canned transcription failure"),
        "{error:#}"
    );
    let Recognizer::Nemotron(live) = &recognizer else {
        unreachable!()
    };
    assert_eq!(live.replay, bytes);
    assert!(rx.try_iter().all(|event| !matches!(
        event,
        AudioEvent::TranscriptionConnection { .. } | AudioEvent::Transcript(_)
    )));
    done.send(())?;
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Canned finalization worker panicked"))??;
    Ok(())
}

#[test]
fn non_text_speech_frames_are_ignored_until_the_commit_acknowledgement() -> Result<()> {
    let (done, wait) = mpsc::channel();
    let (port, worker) = scripted_websocket(move |mut socket| {
        socket.send(Message::Text(
            json!({"type":"session.updated"}).to_string().into(),
        ))?;
        socket.send(Message::Binary(vec![1, 2, 3].into()))?;
        socket.send(Message::Ping(vec![4].into()))?;
        socket.send(Message::Pong(vec![5].into()))?;
        socket.send(Message::Text(
            json!({"type":"input_audio_buffer.committed"})
                .to_string()
                .into(),
        ))?;
        wait.recv_timeout(Duration::from_secs(2))?;
        Ok(())
    })?;
    let mut socket = connect_with_timeout(port, Duration::from_secs(2))?;
    let (tx, rx) = mpsc::channel();
    assert!(drain_until(
        &mut socket,
        &tx,
        "microphone",
        Utc::now(),
        &mut 0.,
        &mut 0.,
        None
    )?);
    assert!(rx.try_recv().is_err());
    done.send(())?;
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Canned socket worker panicked"))??;
    Ok(())
}

#[test]
fn a_rejected_session_after_checkpoint_does_not_duplicate_already_finalized_speech() -> Result<()> {
    let (port, worker) = scripted_sessions(vec![
        Box::new(|mut socket| {
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            loop {
                if let Message::Text(text) = socket.read()? {
                    let request: Value = serde_json::from_str(&text)?;
                    if request["type"] == "input_audio_buffer.commit" {
                        socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Finalized before reconnect","audio_processed":0.02,"words":[{"start":0.,"end":0.02}]}).to_string().into()))?;
                        return Ok(());
                    }
                }
            }
        }),
        Box::new(|mut socket| {
            socket.send(Message::Text(
                json!({"type":"error","message":"Next session rejected"})
                    .to_string()
                    .into(),
            ))?;
            Ok(())
        }),
    ])?;
    let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
    let (tx, rx) = mpsc::channel();
    let started = Utc::now();
    recognizer.push(
        1000i16.to_le_bytes().repeat(320),
        &tx,
        "microphone",
        started,
    )?;
    let error = recognizer
        .checkpoint(&tx, "microphone", started, &mut 0.)
        .unwrap_err();
    assert!(
        error.to_string().contains("Next session rejected"),
        "{error:#}"
    );
    let delivered = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(delivered.iter().filter(|event|matches!(event,AudioEvent::Transcript(segment) if segment.text=="Finalized before reconnect")).count(),1);
    assert!(
        !delivered
            .iter()
            .any(|event| matches!(event, AudioEvent::TranscriptionConnection { .. }))
    );
    let Recognizer::Nemotron(live) = recognizer else {
        unreachable!()
    };
    assert_eq!(live.frames, 0);
    assert!(live.replay.is_empty());
    assert!((live.offset - 0.02).abs() < 0.0001);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Canned sessions panicked"))??;
    Ok(())
}

#[test]
fn initialization_reports_an_abrupt_transport_loss_and_bounds_connection_retries() -> Result<()> {
    let (port, worker) = scripted_websocket(|socket| {
        // Drop the TCP connection without a WebSocket close frame or a readiness event.
        drop(socket);
        Ok(())
    })?;
    let error = connect_with_timeout(port, Duration::from_secs(2)).unwrap_err();
    assert!(
        error.to_string().contains("without closing handshake"),
        "{error:#}"
    );
    worker.join().expect("Scripted socket panicked")?;
    let absent = TcpListener::bind("127.0.0.1:0")?;
    let port = absent.local_addr()?.port();
    drop(absent);
    let error = connect_with_timeout(port, Duration::from_millis(1)).unwrap_err();
    assert!(error.to_string().contains("Unable to connect"), "{error:#}");
    Ok(())
}

#[test]
fn an_accepted_tcp_connection_cannot_stall_the_websocket_handshake_indefinitely() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (release, wait) = mpsc::channel();
    let server = thread::spawn(move || -> Result<()> {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut request = [0; 1024];
        use std::io::Read;
        assert!(stream.read(&mut request)? > 0);
        // Hold the connection open without acknowledging its HTTP upgrade.
        // The fallback bounds the test even if the client has no timeout.
        let _ = wait.recv_timeout(Duration::from_secs(2));
        Ok(())
    });
    let started = Instant::now();
    let result = connect_with_timeout(port, Duration::from_millis(40));
    let elapsed = started.elapsed();
    let _ = release.send(());
    server.join().expect("Stalled handshake fixture panicked")?;
    assert!(result.is_err());
    assert!(
        elapsed < Duration::from_secs(1),
        "Handshake took {elapsed:?}"
    );
    Ok(())
}

#[test]
fn local_speech_sockets_keep_low_latency_and_poll_timeouts_after_the_upgrade() -> Result<()> {
    let (release, wait) = mpsc::channel();
    let (port, server) = scripted_websocket(move |mut socket| {
        socket.send(Message::Text(
            json!({"type":"session.updated"}).to_string().into(),
        ))?;
        wait.recv_timeout(Duration::from_secs(2))?;
        Ok(())
    })?;
    let socket = connect_with_timeout(port, Duration::from_secs(2))?;
    assert!(socket.get_ref().nodelay()?);
    assert_eq!(
        socket.get_ref().read_timeout()?,
        Some(Duration::from_millis(10))
    );
    assert_eq!(
        socket.get_ref().write_timeout()?,
        Some(Duration::from_secs(5))
    );
    release.send(())?;
    server
        .join()
        .expect("Socket configuration fixture panicked")?;
    Ok(())
}

mod transport_policy_contracts {
    use super::*;

    #[test]
    fn socket_read_can_wait_only_for_temporary_read_unavailability() {
        use std::io::ErrorKind;
        for kind in [ErrorKind::WouldBlock, ErrorKind::TimedOut] {
            assert!(
                socket_read_can_wait(kind),
                "Temporary read {kind:?} was treated as a broken connection"
            );
        }
        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::NotConnected,
            ErrorKind::BrokenPipe,
            ErrorKind::UnexpectedEof,
            ErrorKind::PermissionDenied,
            ErrorKind::Interrupted,
            ErrorKind::Other,
        ] {
            assert!(
                !socket_read_can_wait(kind),
                "Connection failure {kind:?} was silently treated as pending speech"
            );
        }
    }

    struct ReadFault {
        first_error: Option<std::io::ErrorKind>,
        response: std::io::Cursor<Vec<u8>>,
        reads: usize,
        written: Vec<u8>,
    }
    impl std::io::Read for ReadFault {
        fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            if let Some(kind) = self.first_error.take() {
                return Err(std::io::Error::from(kind));
            }
            std::io::Read::read(&mut self.response, data)
        }
    }
    impl std::io::Write for ReadFault {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn canned_frames(
        first_error: Option<std::io::ErrorKind>,
        frames: &[Message],
    ) -> Result<WebSocket<ReadFault>> {
        use tungstenite::protocol::Role;
        let mut encoder =
            WebSocket::from_raw_socket(std::io::Cursor::new(Vec::new()), Role::Server, None);
        for message in frames {
            encoder.send(message.clone())?;
        }
        Ok(WebSocket::from_raw_socket(
            ReadFault {
                first_error,
                response: std::io::Cursor::new(encoder.get_ref().get_ref().clone()),
                reads: 0,
                written: vec![],
            },
            Role::Client,
            None,
        ))
    }
    fn read_fault(kind: std::io::ErrorKind, response: Value) -> Result<WebSocket<ReadFault>> {
        canned_frames(Some(kind), &[Message::Text(response.to_string().into())])
    }

    #[test]
    fn readiness_waits_for_temporary_reads_and_never_swallows_fatal_transport_errors() -> Result<()>
    {
        use std::io::ErrorKind;
        for (kind, pending) in [
            (ErrorKind::WouldBlock, true),
            (ErrorKind::TimedOut, true),
            (ErrorKind::ConnectionReset, false),
            (ErrorKind::BrokenPipe, false),
            (ErrorKind::PermissionDenied, false),
        ] {
            let mut socket = read_fault(kind, json!({"type":"session.updated"}))?;
            let result =
                confirm_transcription_ready(&mut socket, Instant::now() + Duration::from_secs(1));
            if pending {
                result?;
                assert_eq!(socket.get_ref().reads, 2);
            } else {
                let error = result.unwrap_err();
                assert!(
                    matches!(error.downcast_ref::<tungstenite::Error>(),Some(tungstenite::Error::Io(error)) if error.kind()==kind),
                    "{error:#}"
                );
                assert_eq!(
                    socket.get_ref().reads,
                    1,
                    "Fatal transport failure was retried"
                );
            }
            assert!(
                !socket.get_ref().written.is_empty(),
                "Readiness never sent its session configuration"
            );
        }
        Ok(())
    }
    #[test]
    fn live_reads_leave_temporary_errors_pending_and_never_swallow_a_broken_transport() -> Result<()>
    {
        use std::io::ErrorKind;
        for (kind, pending) in [
            (ErrorKind::WouldBlock, true),
            (ErrorKind::TimedOut, true),
            (ErrorKind::ConnectionReset, false),
            (ErrorKind::BrokenPipe, false),
            (ErrorKind::PermissionDenied, false),
        ] {
            let mut socket = read_fault(kind, json!({"type":"input_audio_buffer.committed"}))?;
            let (tx, _rx) = mpsc::channel();
            let mut end = 0.;
            let mut finalized = 0.;
            let result = drain_until(
                &mut socket,
                &tx,
                "microphone",
                Utc::now(),
                &mut end,
                &mut finalized,
                None,
            );
            if pending {
                assert!(!result?);
                assert_eq!(socket.get_ref().reads, 1);
                assert!(drain_until(
                    &mut socket,
                    &tx,
                    "microphone",
                    Utc::now(),
                    &mut end,
                    &mut finalized,
                    None
                )?);
                assert_eq!(socket.get_ref().reads, 2);
            } else {
                let error = result.unwrap_err();
                assert!(
                    matches!(error.downcast_ref::<tungstenite::Error>(),Some(tungstenite::Error::Io(error)) if error.kind()==kind),
                    "{error:#}"
                );
                assert_eq!(
                    socket.get_ref().reads,
                    1,
                    "Fatal transport failure was silently swallowed"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn canned_readiness_rejects_bad_frames_ignores_non_ready_messages_and_preserves_its_deadline()
    -> Result<()> {
        for (message, expected) in initialization_failures() {
            let mut socket = canned_frames(None, &[message])?;
            let error =
                confirm_transcription_ready(&mut socket, Instant::now() + Duration::from_secs(1))
                    .unwrap_err();
            assert!(error.to_string().contains(expected), "{error:#}");
        }
        let mut socket = canned_frames(
            None,
            &[
                Message::Binary(vec![1, 2, 3].into()),
                Message::Text(json!({"type":"session.created"}).to_string().into()),
                Message::Text(json!({"type":"session.updated"}).to_string().into()),
            ],
        )?;
        confirm_transcription_ready(&mut socket, Instant::now() + Duration::from_secs(1))?;
        assert!(!socket.get_ref().written.is_empty());
        let mut socket = canned_frames(None, &[])?;
        let error =
            confirm_transcription_ready(&mut socket, Instant::now() - Duration::from_millis(1))
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("did not confirm transcription readiness")
        );
        assert_eq!(
            socket.get_ref().reads,
            0,
            "Expired readiness still tried reading the transport"
        );
        Ok(())
    }
}

#[test]
fn small_live_packets_are_batched_and_the_final_partial_packet_is_not_lost() -> Result<()> {
    let (port, worker) = scripted_websocket(|mut socket| {
        socket.send(Message::Text(
            json!({"type":"session.updated"}).to_string().into(),
        ))?;
        let mut packets = Vec::new();
        loop {
            match socket.read()? {
                Message::Binary(data) => packets.push(data.to_vec()),
                Message::Text(text) if text.contains("input_audio_buffer.commit") => {
                    socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Complete short phrase","audio_processed":0.13,"words":[{"start":0.,"end":0.13}]}).to_string().into()))?;
                    socket.send(Message::Text(
                        json!({"type":"input_audio_buffer.committed"})
                            .to_string()
                            .into(),
                    ))?;
                    assert_eq!(
                        packets.iter().map(Vec::len).collect::<Vec<_>>(),
                        [3200, 960]
                    );
                    assert_eq!(
                        packets.concat(),
                        (0..13).flat_map(|i| vec![i as u8; 320]).collect::<Vec<_>>()
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
    })?;
    let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
    let (tx, rx) = mpsc::channel();
    let started = Utc::now();
    for index in 0..13 {
        recognizer.push(vec![index as u8; 320], &tx, "microphone", started)?;
        let Recognizer::Nemotron(live) = &recognizer else {
            unreachable!()
        };
        assert!(live.pending.len() < LIVE_PACKET_BYTES);
        assert_eq!(live.replay.len(), (index + 1) * 320);
    }
    recognizer.finish(&tx, "microphone", started, &mut 0.)?;
    let Recognizer::Nemotron(live) = &recognizer else {
        unreachable!()
    };
    assert!(live.pending.is_empty());
    assert!(rx.try_iter().any(|event| matches!(event, AudioEvent::Transcript(segment) if segment.text == "Complete short phrase" && segment.end == started + ChronoDuration::milliseconds(130))));
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Batching server panicked"))??;
    Ok(())
}

#[test]
fn reconnect_replays_a_partial_batch_once_before_committing_the_tail() -> Result<()> {
    let (release, wait) = mpsc::channel();
    let bytes = 1000i16.to_le_bytes().repeat(320);
    let expected = bytes.clone();
    let (port, worker) = scripted_sessions(vec![
        Box::new(move |mut socket| {
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            wait.recv_timeout(Duration::from_secs(2))?;
            socket.close(None)?;
            Ok(())
        }),
        Box::new(move |mut socket| {
            socket.send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))?;
            let Message::Binary(replayed) = socket.read()? else {
                bail!("No replayed pending audio")
            };
            assert_eq!(replayed.as_ref(), expected);
            let Message::Text(commit) = socket.read()? else {
                bail!("Pending audio was sent twice")
            };
            assert!(commit.contains("input_audio_buffer.commit"));
            socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Retained tail","audio_processed":0.02,"words":[{"start":0.,"end":0.02}]}).to_string().into()))?;
            socket.send(Message::Text(
                json!({"type":"input_audio_buffer.committed"})
                    .to_string()
                    .into(),
            ))?;
            Ok(())
        }),
    ])?;
    let mut recognizer = Recognizer::new(port, ModelChoice::Nemotron)?;
    let (tx, rx) = mpsc::channel();
    let started = Utc::now();
    recognizer.push(bytes, &tx, "microphone", started)?;
    release.send(())?;
    let until = Instant::now() + Duration::from_secs(2);
    let mut events = Vec::new();
    loop {
        recognizer.poll(&tx, "microphone", started, &mut 0.)?;
        events.extend(rx.try_iter());
        if events.iter().any(|e| {
            matches!(
                e,
                AudioEvent::TranscriptionConnection {
                    recovering: false,
                    ..
                }
            )
        }) {
            break;
        }
        anyhow::ensure!(Instant::now() < until, "No successful reconnect");
        thread::sleep(Duration::from_millis(1));
    }
    let Recognizer::Nemotron(live) = &recognizer else {
        unreachable!()
    };
    assert!(live.pending.is_empty());
    recognizer.finish(&tx, "microphone", started, &mut 0.)?;
    assert!(
        rx.try_iter()
            .any(|e| matches!(e, AudioEvent::Transcript(s) if s.text == "Retained tail"))
    );
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Reconnect script panicked"))??;
    Ok(())
}
