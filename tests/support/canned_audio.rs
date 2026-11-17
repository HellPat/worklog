//! CPAL-compatible canned devices. All samples stay in memory.
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    *,
};
use std::{
    fmt,
    hash::{Hash, Hasher},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    Glitch,
    Enumerate,
    Config,
    Build,
    PermissionDenied,
    Play,
    Callback,
    NoCallbacks,
    CallbackDisconnected,
    Silent,
}
#[derive(Default, Debug)]
pub struct Audit {
    pub plays: AtomicUsize,
    pub drops: AtomicUsize,
    pub output: Mutex<Vec<f32>>,
}
#[derive(Clone, Debug)]
pub struct Device {
    pub format: SampleFormat,
    pub fault: Fault,
    pub audit: Arc<Audit>,
    pub sample_count: usize,
    pub amplitude: f32,
}
impl PartialEq for Device {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.audit, &other.audit)
    }
}
impl Eq for Device {}
impl Hash for Device {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.audit).hash(state);
    }
}
impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Canned device")
    }
}
#[derive(Clone)]
pub struct Host {
    pub device: Device,
    pub missing: bool,
}
impl Host {
    pub fn new(format: SampleFormat, fault: Fault) -> Self {
        Self {
            device: Device {
                format,
                fault,
                audit: Arc::default(),
                sample_count: 256,
                amplitude: 0.25,
            },
            missing: false,
        }
    }
}
pub fn default_host() -> Host {
    Host::new(SampleFormat::F32, Fault::None)
}
fn error(stage: &str) -> Error {
    Error::with_message(
        ErrorKind::DeviceNotAvailable,
        format!("Canned {stage} failure"),
    )
}
impl HostTrait for Host {
    type Device = Device;
    type Devices = std::vec::IntoIter<Device>;
    fn is_available() -> bool {
        true
    }
    fn devices(&self) -> Result<Self::Devices, Error> {
        if self.device.fault == Fault::Enumerate {
            return Err(error("enumeration"));
        }
        Ok(if self.missing {
            vec![]
        } else {
            vec![self.device.clone()]
        }
        .into_iter())
    }
    fn default_input_device(&self) -> Option<Device> {
        (!self.missing).then(|| self.device.clone())
    }
    fn default_output_device(&self) -> Option<Device> {
        self.default_input_device()
    }
}
pub struct Stream {
    action: Mutex<Option<Box<dyn FnMut() + Send>>>,
    fault: Fault,
    audit: Arc<Audit>,
}
impl StreamTrait for Stream {
    fn play(&self) -> Result<(), Error> {
        self.audit.plays.fetch_add(1, Ordering::Relaxed);
        if self.fault == Fault::Play {
            return Err(error("play"));
        }
        {
            let mut action = self.action.lock().unwrap();
            if let Some(action) = action.as_mut() {
                action();
            }
            if self.fault == Fault::CallbackDisconnected {
                // Emulate a backend dropping its callback without reporting an error.
                action.take();
            }
        }
        Ok(())
    }
    fn pause(&self) -> Result<(), Error> {
        Ok(())
    }
    fn buffer_size(&self) -> Result<FrameCount, Error> {
        Ok(128)
    }
    fn now(&self) -> StreamInstant {
        StreamInstant::ZERO
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.audit.drops.fetch_add(1, Ordering::Relaxed);
    }
}
impl Device {
    fn stream(&self, action: impl FnMut() + Send + 'static) -> Result<Stream, Error> {
        if self.fault == Fault::Build {
            return Err(error("build"));
        }
        if self.fault == Fault::PermissionDenied {
            return Err(Error::with_message(
                ErrorKind::PermissionDenied,
                "Canned permission denial",
            ));
        }
        Ok(Stream {
            action: Mutex::new(Some(Box::new(action))),
            fault: self.fault,
            audit: self.audit.clone(),
        })
    }
}
impl DeviceTrait for Device {
    type SupportedInputConfigs = std::iter::Empty<SupportedStreamConfigRange>;
    type SupportedOutputConfigs = std::iter::Empty<SupportedStreamConfigRange>;
    type Stream = Stream;
    fn description(&self) -> Result<DeviceDescription, Error> {
        Ok(DeviceDescriptionBuilder::new("Canned device").build())
    }
    fn id(&self) -> Result<DeviceId, Error> {
        Ok(DeviceId::new(HostId::CoreAudio, "canned"))
    }
    fn supports_input(&self) -> bool {
        true
    }
    fn supports_output(&self) -> bool {
        true
    }
    fn supported_input_configs(&self) -> Result<Self::SupportedInputConfigs, Error> {
        Ok(std::iter::empty())
    }
    fn supported_output_configs(&self) -> Result<Self::SupportedOutputConfigs, Error> {
        Ok(std::iter::empty())
    }
    fn default_input_config(&self) -> Result<SupportedStreamConfig, Error> {
        if self.fault == Fault::Config {
            return Err(error("configuration"));
        }
        Ok(SupportedStreamConfig::new(
            2,
            48_000,
            SupportedBufferSize::Unknown,
            self.format,
        ))
    }
    fn default_output_config(&self) -> Result<SupportedStreamConfig, Error> {
        self.default_input_config()
    }
    fn build_input_stream<T, D, E>(
        &self,
        _: StreamConfig,
        mut data: D,
        mut errors: E,
        _: Option<Duration>,
    ) -> Result<Stream, Error>
    where
        T: SizedSample,
        D: FnMut(&[T], &InputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        let fault = self.fault;
        let sample_count = self.sample_count;
        let amplitude = self.amplitude;
        self.stream(move || {
            if fault == Fault::Glitch {
                errors(Error::new(ErrorKind::Xrun));
            }
            if fault == Fault::Callback {
                errors(error("callback"));
                return;
            }
            if fault == Fault::NoCallbacks {
                return;
            }
            let silence = fault == Fault::Silent;
            let sample =
                T::Float::from_sample(if silence { 0f32 } else { amplitude }).to_sample::<T>();
            let samples = vec![sample; sample_count];
            let info = InputCallbackInfo::new(InputStreamTimestamp {
                callback: StreamInstant::ZERO,
                capture: StreamInstant::ZERO,
            });
            data(&samples, &info);
        })
    }
    fn build_output_stream<T, D, E>(
        &self,
        _: StreamConfig,
        mut data: D,
        mut errors: E,
        _: Option<Duration>,
    ) -> Result<Stream, Error>
    where
        T: SizedSample,
        D: FnMut(&mut [T], &OutputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        let fault = self.fault;
        let audit = self.audit.clone();
        self.stream(move || {
            if fault == Fault::Callback {
                errors(error("callback"));
                return;
            }
            if fault == Fault::NoCallbacks {
                return;
            }
            let mut samples = vec![T::EQUILIBRIUM; 96_000];
            let info = OutputCallbackInfo::new(OutputStreamTimestamp {
                callback: StreamInstant::ZERO,
                playback: StreamInstant::ZERO,
            });
            data(&mut samples, &info);
            let output = samples
                .into_iter()
                .map(|x| x.to_float_sample().to_sample::<f32>())
                .collect();
            *audit.output.lock().unwrap() = output;
        })
    }
    fn build_input_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        _: D,
        _: E,
        _: Option<Duration>,
    ) -> Result<Stream, Error>
    where
        D: FnMut(&Data, &InputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        panic!("Use typed canned streams")
    }
    fn build_output_stream_raw<D, E>(
        &self,
        _: StreamConfig,
        _: SampleFormat,
        _: D,
        _: E,
        _: Option<Duration>,
    ) -> Result<Stream, Error>
    where
        D: FnMut(&mut Data, &OutputCallbackInfo) + Send + 'static,
        E: FnMut(Error) + Send + 'static,
    {
        panic!("Use typed canned streams")
    }
}

pub struct Clock {
    epoch: Instant,
    elapsed: Mutex<Duration>,
    calls: AtomicUsize,
    pub step: Duration,
}
impl Default for Clock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            elapsed: Mutex::new(Duration::ZERO),
            calls: AtomicUsize::new(0),
            step: Duration::ZERO,
        }
    }
}
impl Clock {
    pub fn elapsed(&self) -> Duration {
        *self.elapsed.lock().unwrap()
    }
}
impl crate::time_source::TimeSource for Clock {
    fn now(&self) -> Instant {
        assert!(
            self.calls.fetch_add(1, Ordering::Relaxed) < 100_000,
            "Canned operation stopped advancing virtual time"
        );
        let mut elapsed = self.elapsed.lock().unwrap();
        assert!(
            *elapsed <= Duration::from_secs(120),
            "Canned operation ignored its deadline or cancellation"
        );
        let now = self.epoch + *elapsed;
        *elapsed += self.step;
        now
    }
    fn sleep(&self, duration: Duration) {
        *self.elapsed.lock().unwrap() += duration;
    }
}
