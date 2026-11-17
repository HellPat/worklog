//! Independent lifecycle supervisors. Payloads go directly to storage/live endpoints.
use super::{
    protocol::{self, Phase, SensorId, Start, Status},
    spawn,
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
#[derive(Clone)]
enum Command {
    Start(Value),
    Stop,
    Configure(Value),
}

fn update_status(
    states: &Mutex<BTreeMap<SensorId, Status>>,
    sensor: SensorId,
    update: impl FnOnce(&mut Status),
) {
    if let Ok(mut states) = states.lock() {
        update(states.entry(sensor).or_default());
    }
}

fn apply_start_request(state: &mut Status) {
    if matches!(state.phase, Phase::Stopped | Phase::Failed) {
        state.phase = Phase::Starting;
    }
}

fn apply_stop_request(state: &mut Status) {
    if state.phase != Phase::Stopped {
        state.phase = Phase::Stopping;
    }
}
pub fn run(db: &Path, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let listener = protocol::listen(&dir.join("control.sock"))?;
    listener.set_nonblocking(true)?;
    let shutting_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let storage_path = dir.join("storage.sock");
    let mut storage = if protocol::call::<Value>(
        &storage_path,
        "initialize",
        json!({"protocol":protocol::VERSION}),
    )
    .is_ok()
    {
        None
    } else {
        Some(spawn("storage", db, dir)?)
    };
    let statuses = Arc::new(Mutex::new(
        [SensorId::Audio, SensorId::Activity]
            .into_iter()
            .map(|id| (id, Status::default()))
            .collect::<BTreeMap<_, _>>(),
    ));
    let mut senders = BTreeMap::new();
    for sensor in [SensorId::Audio, SensorId::Activity] {
        let (tx, rx) = mpsc::channel();
        senders.insert(sensor, tx);
        let states = statuses.clone();
        let db = db.to_owned();
        let dir = dir.to_owned();
        thread::spawn(move || {
            let mut child: Option<std::process::Child> = None;
            let existing_endpoint = dir.join(format!("{}.sock", sensor.name()));
            let mut adopted =
                protocol::call::<Status>(&existing_endpoint, "sensor.status", json!({}))
                    .ok()
                    .and_then(|s| s.pid);
            let mut desired = adopted.is_some();
            let mut discovery_enabled = true;
            let mut config = json!({});
            let mut pending_configuration = false;
            let mut generation = 0;
            let mut timing = WorkerTiming {
                retry: Instant::now(),
                failures: 0,
                last_heartbeat: Instant::now(),
            };
            loop {
                let endpoint = dir.join(format!("{}.sock", sensor.name()));
                for command in rx.try_iter() {
                    match command {
                        Command::Start(settings) => {
                            discovery_enabled = true;
                            config = settings;
                            pending_configuration = true;
                            desired = true;
                            timing.retry = Instant::now();
                        }
                        Command::Stop => {
                            discovery_enabled = false;
                            desired = false;
                            pending_configuration = false;
                            if child.is_none() && adopted.is_none() {
                                update_status(&states, sensor, |s| s.phase = Phase::Stopped);
                            }
                            if child.is_some() || adopted.is_some() {
                                let _ =
                                    protocol::call::<Value>(&endpoint, "sensor.stop", json!({}));
                                update_status(&states, sensor, |s| s.phase = Phase::Stopping);
                            }
                        }
                        Command::Configure(settings) => {
                            config = settings.clone();
                            timing.retry = Instant::now();
                            // The sensor socket may not exist yet during startup.
                            // Keep the newest choice until the sensor acknowledges it.
                            pending_configuration = true;
                        }
                    }
                }
                if pending_configuration
                    && (child.is_some() || adopted.is_some())
                    && protocol::call::<Value>(&endpoint, "sensor.configure", config.clone())
                        .is_ok()
                {
                    pending_configuration = false;
                }
                if discovery_enabled && child.is_none() && adopted.is_none() && endpoint.exists() {
                    if let Ok(status) =
                        protocol::call::<Status>(&endpoint, "sensor.status", json!({}))
                    {
                        if matches!(
                            status.phase,
                            Phase::Starting | Phase::Running | Phase::Recovering | Phase::Failed
                        ) {
                            adopted = status.pid;
                            desired = adopted.is_some();
                        }
                    }
                }
                if let Some(pid) = adopted {
                    if !desired {
                        let _ = protocol::call::<Value>(&endpoint, "sensor.stop", json!({}));
                    }
                    match protocol::call::<Status>(&endpoint, "sensor.status", json!({})) {
                        Ok(mut status) => {
                            status.pid = Some(pid);
                            status.generation = generation;
                            update_status(&states, sensor, |s| *s = status);
                        }
                        Err(error) => {
                            if std::os::unix::net::UnixStream::connect(&endpoint).is_err() {
                                adopted = None;
                                update_status(&states, sensor, |s| {
                                    *s = disconnected_status(desired, error.to_string());
                                });
                            }
                        }
                    }
                }
                poll_owned_sensor(
                    &mut child,
                    WorkerContext {
                        sensor,
                        desired,
                        generation,
                        states: &states,
                    },
                    &mut timing,
                    Instant::now,
                    || protocol::call::<Status>(&endpoint, "sensor.status", json!({})),
                    || {
                        let _ = protocol::call::<Value>(&endpoint, "sensor.stop", json!({}));
                    },
                );
                if timing.last_heartbeat.elapsed() > Duration::from_secs(10)
                    && let Some(worker) = &mut child
                {
                    let _ = worker.kill();
                    let _ = worker.wait();
                    timing.last_heartbeat = Instant::now();
                }
                if desired && child.is_none() && adopted.is_none() && Instant::now() >= timing.retry
                {
                    generation += 1;
                    let result = (|| -> Result<_> {
                        std::fs::write(
                            dir.join(format!("{}-config.json", sensor.name())),
                            serde_json::to_vec(&config)?,
                        )?;
                        spawn(sensor.name(), &db, &dir)
                    })();
                    match result {
                        Ok(worker) => {
                            let pid = worker.id();
                            child = Some(worker);
                            timing.last_heartbeat = Instant::now();
                            update_status(&states, sensor, |s| {
                                *s = Status {
                                    phase: Phase::Starting,
                                    pid: Some(pid),
                                    error: None,
                                    generation,
                                };
                            });
                        }
                        Err(e) => {
                            timing.retry = Instant::now() + Duration::from_secs(2);
                            update_status(&states, sensor, |s| {
                                *s = Status {
                                    phase: Phase::Failed,
                                    pid: None,
                                    error: Some(e.to_string()),
                                    generation,
                                };
                            });
                        }
                    }
                }
                thread::sleep(Duration::from_millis(80));
            }
        });
    }
    // Wait for schema initialization before starting the scoped agent API.
    let until = Instant::now() + Duration::from_secs(60);
    while protocol::call::<Value>(
        &storage_path,
        "initialize",
        json!({"protocol":protocol::VERSION}),
    )
    .is_err()
    {
        anyhow::ensure!(Instant::now() < until, "Storage initialization timed out");
        thread::sleep(Duration::from_millis(50));
    }
    let mut storage_check = Instant::now();
    loop {
        if shutting_down.load(std::sync::atomic::Ordering::Relaxed)
            && statuses
                .lock()
                .is_ok_and(|s| s.values().all(|s| s.phase == Phase::Stopped))
        {
            // Never respawn storage while shutting it down. A just-started
            // replacement may not have bound its socket yet: retry, don't wait
            // forever for a process which has never received the stop command.
            if storage_shutdown_finished(
                &mut storage,
                || protocol::call::<Value>(&storage_path, "host.shutdown", json!({})).map(|_| ()),
                || std::os::unix::net::UnixStream::connect(&storage_path).is_ok(),
            )? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        if storage.is_none() && storage_check.elapsed() > Duration::from_secs(1) {
            storage_check = Instant::now();
            if protocol::call::<Value>(
                &storage_path,
                "initialize",
                json!({"protocol":protocol::VERSION}),
            )
            .is_err()
            {
                storage = Some(spawn("storage", db, dir)?);
            }
        }
        if let Some(child) = &mut storage {
            if child.try_wait()?.is_some() {
                storage = Some(spawn("storage", db, dir)?);
            }
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let shutdown = shutting_down.clone();
        let senders = senders.clone();
        let statuses = statuses.clone();
        thread::spawn(move || {
            let _ = protocol::serve_connection(stream, |method, params| match method {
                "initialize" => protocol::initialize(params),
                "rpc.discover" => Ok(protocol::discover()),
                "sensors.list" => Ok(
                    json!({"available":protocol::bundled(),"status":*statuses.lock().map_err(|_|anyhow::anyhow!("Status lock"))?}),
                ),
                "host.shutdown" => {
                    for sender in senders.values() {
                        sender.send(Command::Stop)?;
                    }
                    shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok(json!(true))
                }
                "sensor.start" => {
                    anyhow::ensure!(
                        !shutdown.load(std::sync::atomic::Ordering::Relaxed),
                        "Host is closing"
                    );
                    let request: Start = serde_json::from_value(params)?;
                    update_status(&statuses, request.sensor, apply_start_request);
                    senders[&request.sensor].send(Command::Start(request.config))?;
                    Ok(json!(true))
                }
                "sensor.stop" => {
                    let sensor: SensorId = serde_json::from_value(params["sensor"].clone())?;
                    update_status(&statuses, sensor, apply_stop_request);
                    senders[&sensor].send(Command::Stop)?;
                    Ok(json!(true))
                }
                "sensor.configure" => {
                    let request: Start = serde_json::from_value(params)?;
                    senders[&request.sensor].send(Command::Configure(request.config))?;
                    Ok(json!(true))
                }
                _ => bail!("Unknown orchestrator method: {method}"),
            });
        });
    }
}

trait SensorProcess {
    fn id(&self) -> u32;
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>>;
}
impl SensorProcess for std::process::Child {
    fn id(&self) -> u32 {
        std::process::Child::id(self)
    }
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        std::process::Child::try_wait(self)
    }
}

struct WorkerTiming {
    retry: Instant,
    failures: u32,
    last_heartbeat: Instant,
}
struct WorkerContext<'a> {
    sensor: SensorId,
    desired: bool,
    generation: u64,
    states: &'a Mutex<BTreeMap<SensorId, Status>>,
}

fn poll_owned_sensor<P: SensorProcess>(
    child: &mut Option<P>,
    context: WorkerContext<'_>,
    timing: &mut WorkerTiming,
    now: impl Fn() -> Instant,
    status: impl FnOnce() -> Result<Status>,
    stop: impl FnOnce(),
) {
    let WorkerContext {
        sensor,
        desired,
        generation,
        states,
    } = context;
    if let Some(worker) = child.as_mut() {
        match worker.try_wait() {
            Ok(Some(exit)) => {
                *child = None;
                if desired {
                    timing.failures += 1;
                    timing.retry = now() + Duration::from_secs(1u64 << timing.failures.min(4));
                }
                update_status(states, sensor, |state| {
                    *state = Status {
                        phase: if desired {
                            Phase::Recovering
                        } else {
                            Phase::Stopped
                        },
                        pid: None,
                        error: (!exit.success())
                            .then(|| format!("{} sensor exited: {exit}", sensor.name())),
                        generation,
                    };
                });
            }
            Ok(None) => {
                if !desired {
                    stop();
                }
                if let Ok(mut state) = status() {
                    timing.last_heartbeat = now();
                    state.pid = Some(worker.id());
                    state.generation = generation;
                    update_status(states, sensor, |stored| *stored = state);
                }
            }
            Err(_) => {}
        }
    }
}

fn disconnected_status(desired: bool, error: String) -> Status {
    Status {
        phase: if desired {
            Phase::Recovering
        } else {
            Phase::Stopped
        },
        error: Some(error),
        ..Default::default()
    }
}

trait ShutdownProcess {
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>>;
    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus>;
}
impl ShutdownProcess for std::process::Child {
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        std::process::Child::try_wait(self)
    }
    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        std::process::Child::wait(self)
    }
}

fn storage_shutdown_finished<P: ShutdownProcess>(
    storage: &mut Option<P>,
    shutdown: impl FnOnce() -> Result<()>,
    reachable: impl FnOnce() -> bool,
) -> Result<bool> {
    if let Some(child) = storage.as_mut() {
        if child.try_wait()?.is_some() {
            return Ok(true);
        }
    }
    if shutdown().is_ok() {
        if let Some(mut child) = storage.take() {
            let _ = child.wait();
        }
        return Ok(true);
    }
    Ok(storage.is_none() && !reachable())
}

#[cfg(test)]
#[path = "../../tests/unit/orchestrator_shutdown.rs"]
mod shutdown_contracts;

#[cfg(test)]
#[path = "../../tests/unit/orchestrator_status.rs"]
mod status_contracts;

#[cfg(test)]
#[path = "../../tests/unit/orchestrator_owned.rs"]
mod owned_contracts;
