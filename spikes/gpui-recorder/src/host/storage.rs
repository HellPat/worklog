//! Single sensor-event writer and committed cursor feed. Live state never enters SQLite.
use super::protocol::{self, Durable};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    thread,
};
struct Request {
    method: String,
    params: Value,
    reply: mpsc::Sender<Result<Value>>,
    finished: Option<mpsc::Receiver<()>>,
}
pub fn run(db: &Path, dir: &Path) -> Result<()> {
    let mut store = crate::Store::open(db)?;
    let listener = protocol::listen(&dir.join("storage.sock"))?;
    let (send, receive) = mpsc::channel::<Request>();
    let live = Arc::new(Mutex::new(BTreeMap::<String, Value>::new()));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let send = send.clone();
            let live = live.clone();
            thread::spawn(move || {
                let mut completed = None;
                let _ = protocol::serve_connection(stream, |method, params| {
                    if method == "live.update" {
                        let key = params["key"]
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("Missing live key"))?;
                        anyhow::ensure!(key == "audio" || key == "activity", "Unknown live sensor");
                        live.lock()
                            .map_err(|_| anyhow::anyhow!("Live lock"))?
                            .insert(key.into(), params["value"].clone());
                        return Ok(json!(true));
                    }
                    if method == "live.snapshot" {
                        return Ok(serde_json::to_value(
                            &*live.lock().map_err(|_| anyhow::anyhow!("Live lock"))?,
                        )?);
                    }
                    let (tx, rx) = mpsc::channel();
                    let finished = (method == "host.shutdown").then(|| {
                        let (tx, rx) = mpsc::channel();
                        completed = Some(tx);
                        rx
                    });
                    send.send(Request {
                        method: method.into(),
                        params,
                        reply: tx,
                        finished,
                    })
                    .map_err(|_| anyhow::anyhow!("Storage worker stopped"))?;
                    rx.recv().map_err(anyhow::Error::from)?
                });
                if let Some(completed) = completed {
                    let _ = completed.send(());
                }
            });
        }
    });
    for Request {
        method,
        params,
        reply,
        finished,
    } in receive
    {
        let shutdown = method == "host.shutdown";
        let result = (|| -> Result<Value> {
            match method.as_str() {
                "host.shutdown" => Ok(json!(true)),
                "initialize" => protocol::initialize(params),
                "rpc.discover" => Ok(protocol::discover()),
                "storage.bootstrap" => {
                    if let Some(path) = params["fixture"].as_str() {
                        store.import_transcript(Path::new(path))?;
                    } else {
                        store.seed()?;
                    }
                    Ok(json!(true))
                }
                "events.publish" => {
                    let event: Durable = serde_json::from_value(params)?;
                    match event {
                        Durable::Utterance(segment) => {
                            store.ingest_segment(&segment)?;
                        }
                        Durable::Activity(event) => {
                            store.ingest_activity(event)?;
                        }
                        Durable::Comment { id, time, body } => {
                            store.add_comment_once(&id, time, &body)?;
                        }
                    };
                    Ok(json!({"committed":true,"cursor":store.change_cursor()?}))
                }
                "events.subscribe" => Ok(serde_json::to_value(
                    store.changes_since(params["cursor"].as_i64().unwrap_or(0))?,
                )?),
                _ => bail!("Unknown storage method: {method}"),
            }
        })();
        let _ = reply.send(result);
        if shutdown {
            // The RPC worker must flush the reply before this process exits.
            // Sending the result through its channel does not acknowledge it
            // to the caller yet. Socket writes already have a bounded timeout.
            if let Some(finished) = finished {
                let _ = finished.recv();
            }
            break;
        }
    }
    Ok(())
}
/// Durable outbox survives sensor crashes and storage restarts. Stable IDs make
/// replay safe even if a commit succeeded but its acknowledgement was lost.
pub struct Outbox {
    directory: std::path::PathBuf,
    endpoint: std::path::PathBuf,
}
impl Outbox {
    pub fn new(directory: std::path::PathBuf, endpoint: std::path::PathBuf) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(&directory)?;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        Ok(Self {
            directory,
            endpoint,
        })
    }
    pub fn enqueue(&self, event: &Durable) -> Result<()> {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut file, event)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(self.directory.join(format!(
            "{:020}-{}.json",
            chrono::Utc::now().timestamp_micros(),
            uuid::Uuid::new_v4()
        )))?;
        Ok(())
    }
    pub fn flush_one(&self) -> Result<bool> {
        let mut paths: Vec<_> = std::fs::read_dir(&self.directory)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        paths.sort();
        let Some(path) = paths.first() else {
            return Ok(false);
        };
        let event: Durable = serde_json::from_slice(&std::fs::read(path)?)?;
        let ack: Value = protocol::call(&self.endpoint, "events.publish", event)?;
        anyhow::ensure!(
            ack["committed"] == true,
            "Storage did not acknowledge the event"
        );
        std::fs::remove_file(path)?;
        Ok(true)
    }
    pub fn pending(&self) -> bool {
        std::fs::read_dir(&self.directory).is_ok_and(|mut entries| {
            entries.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|e| e == "json")))
        })
    }
}
