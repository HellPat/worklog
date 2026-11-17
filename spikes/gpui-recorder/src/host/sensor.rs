//! Generic sensor process harness. Slices supply capture and interpretation.
use super::{
    protocol::{self, Durable, Phase, SensorId, Status},
    storage::Outbox,
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
pub trait Sensor {
    fn poll(&mut self) -> Result<Vec<Durable>>;
    fn stop(&mut self);
    fn configure(&mut self, config: Value) -> Result<()>;
    fn finished(&self) -> bool;
    fn status(&self) -> Status;
    fn live(&self) -> Value;
}
enum Control {
    Stop,
    Configure(Value),
}

struct Publishers {
    running: Arc<AtomicBool>,
    workers: Vec<thread::JoinHandle<()>>,
}
impl Drop for Publishers {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
pub fn run(sensor: SensorId, db: &Path, dir: &Path) -> Result<()> {
    run_with_factory(sensor, db, dir, runtime)
}

type Factory = fn(SensorId, &Value, &Path) -> Result<Box<dyn Sensor>>;
fn runtime(sensor: SensorId, config: &Value, db: &Path) -> Result<Box<dyn Sensor>> {
    let runtime: Box<dyn Sensor> = match sensor {
        SensorId::Audio => Box::new(crate::slices::audio::runtime::Runtime::new(config, db)?),
        SensorId::Activity => Box::new(crate::slices::activity::runtime::Runtime::new(db)?),
    };
    Ok(runtime)
}
fn run_with_factory(sensor: SensorId, db: &Path, dir: &Path, factory: Factory) -> Result<()> {
    let config: Value = std::fs::read(dir.join(format!("{}-config.json", sensor.name())))
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()?
        .unwrap_or_else(|| json!({}));
    let state = Arc::new(Mutex::new(Status {
        phase: Phase::Starting,
        pid: Some(std::process::id()),
        ..Default::default()
    }));
    let live = Arc::new(Mutex::new(Value::Null));
    let (commands, receiver) = mpsc::channel();
    let listener = protocol::listen(&dir.join(format!("{}.sock", sensor.name())))?;
    let s = state.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let commands = commands.clone();
            let s = s.clone();
            thread::spawn(move || {
                let _ = protocol::serve_connection(stream, |method, params| match method {
                    "initialize" => protocol::initialize(params),
                    "rpc.discover" => Ok(protocol::discover()),
                    "sensor.status" => Ok(serde_json::to_value(
                        &*s.lock().map_err(|_| anyhow::anyhow!("Status lock"))?,
                    )?),
                    "sensor.stop" => {
                        commands.send(Control::Stop)?;
                        Ok(json!(true))
                    }
                    "sensor.configure" => {
                        commands.send(Control::Configure(serde_json::from_value(params)?))?;
                        Ok(json!(true))
                    }
                    _ => bail!("Unknown sensor method: {method}"),
                });
            });
        }
    });
    let endpoint = |flag: &str| -> Result<std::path::PathBuf> {
        let args: Vec<_> = std::env::args_os().collect();
        let path = args
            .windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| std::path::PathBuf::from(&pair[1]))
            .unwrap_or_else(|| dir.join("storage.sock"));
        anyhow::ensure!(
            path.is_absolute(),
            "Sensor endpoints must be absolute paths"
        );
        Ok(path)
    };
    let events_endpoint = endpoint("--events-socket")?;
    let live_endpoint = endpoint("--live-socket")?;
    let outbox = Arc::new(Outbox::new(
        super::outbox_dir(db).join(sensor.name()),
        events_endpoint,
    )?);
    let mut runtime = factory(sensor, &config, db)?;
    let mut publishers = Publishers {
        running: Arc::new(AtomicBool::new(true)),
        workers: Vec::new(),
    };
    {
        let outbox = outbox.clone();
        let publishing = publishers.running.clone();
        publishers.workers.push(thread::spawn(move || {
            while publishing.load(Ordering::Acquire) {
                if let Some(delay) = publication_pause(outbox.flush_one()) {
                    thread::sleep(delay);
                }
            }
        }));
    }
    {
        let live = live.clone();
        let endpoint = live_endpoint.clone();
        let publishing = publishers.running.clone();
        publishers.workers.push(thread::spawn(move || {
            while publishing.load(Ordering::Acquire) {
                let value = live.lock().map(|v| v.clone()).unwrap_or_default();
                let _ = protocol::call::<Value>(
                    &endpoint,
                    "live.update",
                    json!({"key":sensor.name(),"value":value}),
                );
                thread::sleep(Duration::from_millis(60));
            }
        }));
    }
    let mut stopping = false;
    loop {
        for control in receiver.try_iter() {
            match control {
                Control::Stop => {
                    stopping = true;
                    runtime.stop();
                }
                Control::Configure(config) => runtime.configure(config)?,
            }
        }
        for event in runtime.poll()? {
            outbox.enqueue(&event)?;
        }
        *state.lock().map_err(|_| anyhow::anyhow!("Status lock"))? = runtime.status();
        *live.lock().map_err(|_| anyhow::anyhow!("Live lock"))? = runtime.live();
        if stopping && runtime.finished() && !outbox.pending() {
            if let Ok(mut s) = state.lock() {
                s.phase = Phase::Stopped;
            }
            // A prior live RPC must finish before the terminal snapshot is
            // written; otherwise it can overwrite "stopped" with stale state.
            drop(publishers);
            let mut value = runtime.live();
            value["phase"] = json!("stopped");
            value["drafts"] = json!([]);
            value["levels"] = json!([0, 0, 0, 0, 0]);
            let _ = protocol::call::<Value>(
                &live_endpoint,
                "live.update",
                json!({"key":sensor.name(),"value":value}),
            );
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn publication_pause(result: Result<bool>) -> Option<Duration> {
    match result {
        Ok(true) => None,
        _ => Some(Duration::from_millis(100)),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sensor_delivery.rs"]
mod delivery_contracts;
