//! Worklog protocol v1: JSON-RPC 2.0, one UTF-8 JSON object per line.
//! RPC request IDs identify calls; durable event IDs identify data across retries.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    time::Duration,
};
pub const VERSION: u32 = 1;
pub const MAX_FRAME: usize = 32 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum SensorId {
    Audio,
    Activity,
}
impl SensorId {
    pub fn name(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Activity => "activity",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub id: SensorId,
    pub name: String,
    pub protocol: u32,
    pub gui: String,
    pub events: Vec<String>,
}
pub fn bundled() -> Vec<Manifest> {
    vec![
        Manifest {
            id: SensorId::Audio,
            name: "Audio".into(),
            protocol: VERSION,
            gui: "audio".into(),
            events: vec!["utterance".into(), "voice".into(), "partial".into()],
        },
        Manifest {
            id: SensorId::Activity,
            name: "Computer activity".into(),
            protocol: VERSION,
            gui: "activity".into(),
            events: vec!["activity".into()],
        },
    ]
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Stopped,
    Starting,
    Running,
    Recovering,
    Stopping,
    Failed,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub pid: Option<u32>,
    pub error: Option<String>,
    pub generation: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Start {
    pub sensor: SensorId,
    pub config: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Durable {
    Utterance(crate::model::Segment),
    Activity(crate::activity::ActivityPayload),
    Comment { id: String, time: i64, body: String },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Draft {
    pub id: uuid::Uuid,
    pub source: String,
    pub time: i64,
    pub text: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AudioLive {
    #[serde(default)]
    pub retaining_audio: Option<bool>,
    #[serde(default)]
    pub transcribing: Option<bool>,
    #[serde(default)]
    pub transcript_phase: Option<Phase>,
    pub phase: Phase,
    pub levels: [f32; 5],
    pub input: f32,
    pub active: bool,
    pub drafts: Vec<Draft>,
    pub problem: Option<String>,
    pub switching_input: bool,
    pub switching_output: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub seq: i64,
    pub kind: String,
    pub key: String,
    pub operation: String,
    pub time: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub cursor: i64,
    pub changes: Vec<Change>,
}
pub fn read_frame<R: BufRead>(reader: &mut R) -> Result<Option<Value>> {
    let mut bytes = Vec::new();
    let read = reader
        .take((MAX_FRAME + 1) as u64)
        .read_until(b'\n', &mut bytes)?;
    if read == 0 {
        return Ok(None);
    }
    ensure!(bytes.len() <= MAX_FRAME, "Protocol frame exceeds limit");
    ensure!(bytes.last() == Some(&b'\n'), "Truncated protocol frame");
    Ok(Some(serde_json::from_slice(&bytes)?))
}
pub fn write_frame(w: &mut impl Write, value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() < MAX_FRAME, "Protocol frame exceeds limit");
    bytes.push(b'\n');
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(())
}
pub fn call<T: DeserializeOwned>(path: &Path, method: &str, params: impl Serialize) -> Result<T> {
    let params = serde_json::to_value(params)?;
    let mut stream = UnixStream::connect(path)
        .with_context(|| format!("Cannot connect to {}", path.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    write_frame(
        &mut stream,
        &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
    )?;
    let reply =
        read_frame(&mut BufReader::new(stream))?.context("Endpoint closed without a response")?;
    ensure!(
        reply["jsonrpc"] == "2.0" && reply["id"] == 1,
        "Invalid RPC response"
    );
    if let Some(error) = reply.get("error") {
        bail!("{}", error["message"].as_str().unwrap_or("RPC error"))
    }
    Ok(serde_json::from_value(reply["result"].clone())?)
}
pub fn listen(path: &Path) -> Result<UnixListener> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    // Never remove an endpoint that is still serving another process.
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        ensure!(
            metadata.file_type().is_socket(),
            "Endpoint path is not a socket; refusing to remove it"
        );
        ensure!(
            UnixStream::connect(path).is_err(),
            "Endpoint already active"
        );
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}
pub fn serve_connection(
    mut stream: UnixStream,
    mut handler: impl FnMut(&str, Value) -> Result<Value>,
) -> Result<()> {
    // Supervisors accept on nonblocking listeners. Normalize the accepted
    // socket before framed I/O; macOS may inherit the listener's mode.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let Some(request) = read_frame(&mut BufReader::new(stream.try_clone()?))? else {
        return Ok(());
    };
    let id = request.get("id").cloned();
    let response = if request["jsonrpc"] != "2.0" || !request["method"].is_string() {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Invalid Request"}})
    } else {
        let result = handler(
            request["method"].as_str().unwrap_or_default(),
            request["params"].clone(),
        );
        match result {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err(error) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":format!("{error:#}")}})
            }
        }
    };
    if id.is_some() {
        write_frame(&mut stream, &response)?;
    }
    Ok(())
}
pub fn initialize(params: Value) -> Result<Value> {
    ensure!(
        params["protocol"] == VERSION,
        "Unsupported Worklog protocol version"
    );
    Ok(json!({"protocol":VERSION,"pid":std::process::id(),"sensors":bundled()}))
}
pub fn discover() -> Value {
    serde_json::from_str(include_str!("../../protocol/worklog-v1.openrpc.json"))
        .unwrap_or(Value::Null)
}
