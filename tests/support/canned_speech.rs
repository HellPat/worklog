//! Scripted loopback speech service: real WebSockets, canned recognition results.
use super::*;
#[derive(Clone, Copy)]
pub enum Reply {
    Normal,
    StartupError,
    AudioError,
}
pub struct Server {
    pub port: u16,
    pub bytes: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub fn start() -> Result<Self> {
        Self::with_reply(Reply::Normal)
    }
    pub fn with_reply(reply: Reply) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let bytes = Arc::new(AtomicUsize::new(0));
        let observed = bytes.clone();
        let worker = thread::spawn(move || {
            let mut clients = vec![];
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let stop = stopping.clone();
                        let bytes = observed.clone();
                        clients.push(thread::spawn(move || {
                            let _ = serve(stream, stop, bytes, reply);
                        }));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(_) => break,
                }
            }
            for worker in clients {
                let _ = worker.join();
            }
        });
        Ok(Self {
            port,
            bytes,
            stop,
            worker: Some(worker),
        })
    }
}
fn serve(
    stream: TcpStream,
    stop: Arc<AtomicBool>,
    bytes: Arc<AtomicUsize>,
    reply: Reply,
) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.set_write_timeout(Some(Duration::from_millis(100)))?;
    let mut socket = tungstenite::accept(stream)?;
    let mut frames = 0;
    socket.send(Message::Text(
        json!({"type":"session.created"}).to_string().into(),
    ))?;
    while !stop.load(Ordering::Relaxed) {
        match socket.read() {
            Ok(Message::Text(text)) => {
                let request: Value = serde_json::from_str(&text)?;
                if request["type"] == "session.update" {
                    if matches!(reply, Reply::StartupError) {
                        socket.send(Message::Text(
                            json!({"type":"error","message":"Canned model startup failure"})
                                .to_string()
                                .into(),
                        ))?;
                        break;
                    }
                    socket.send(Message::Text(
                        json!({"type":"session.updated"}).to_string().into(),
                    ))?;
                } else if request["type"] == "input_audio_buffer.commit" {
                    socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Canned final sentence","audio_processed":frames as f64 / 16000.,"words":[{"start":0.,"end":frames as f64 / 16000.}]}).to_string().into()))?;
                    socket.send(Message::Text(
                        json!({"type":"input_audio_buffer.committed"})
                            .to_string()
                            .into(),
                    ))?;
                    frames = 0;
                }
            }
            Ok(Message::Binary(audio)) => {
                if matches!(reply, Reply::AudioError) {
                    socket.send(Message::Text(
                        json!({"type":"error","message":"Canned transcription failure"})
                            .to_string()
                            .into(),
                    ))?;
                    break;
                }
                frames += audio.len() / 2;
                bytes.fetch_add(audio.len(), Ordering::Relaxed);
                socket.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.delta","delta":"Canned live words"}).to_string().into()))?;
            }
            Ok(Message::Close(_)) => break,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
            _ => {}
        }
    }
    Ok(())
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
