//! Thread-local OS boundary; no dialogs or settings are opened by unit tests.
use std::cell::RefCell;
#[derive(Clone)]
pub struct State {
    pub microphone: i32,
    pub requests: usize,
    pub urls: Vec<String>,
    pub opened: bool,
    pub error: Option<String>,
    pub login_status: i32,
    pub login_code: i32,
    pub login_changes: Vec<i32>,
    pub login_settings_opened: usize,
    pub idle_seconds: f64,
}
impl Default for State {
    fn default() -> Self {
        Self {
            microphone: 0,
            requests: 0,
            urls: vec![],
            opened: true,
            error: None,
            login_status: 0,
            login_code: 0,
            login_changes: vec![],
            login_settings_opened: 0,
            idle_seconds: 0.,
        }
    }
}
thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }
pub unsafe fn microphone_status() -> i32 {
    STATE.with(|s| s.borrow().microphone)
}
pub unsafe fn request_microphone() {
    STATE.with(|s| s.borrow_mut().requests += 1);
}
pub unsafe fn login_status() -> i32 {
    STATE.with(|s| s.borrow().login_status)
}
pub unsafe fn set_login_item(enabled: i32) -> i32 {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.login_changes.push(enabled);
        s.login_code
    })
}
pub unsafe fn open_login_settings() {
    STATE.with(|s| s.borrow_mut().login_settings_opened += 1);
}
pub unsafe fn idle_seconds() -> f64 {
    STATE.with(|s| s.borrow().idle_seconds)
}
pub struct Command {
    url: Option<String>,
}
impl Command {
    pub fn new(program: &str) -> Self {
        assert_eq!(program, "/usr/bin/open");
        Self { url: None }
    }
    pub fn arg(&mut self, value: impl AsRef<std::ffi::OsStr>) -> &mut Self {
        self.url = Some(value.as_ref().to_string_lossy().into_owned());
        self
    }
    pub fn status(&mut self) -> std::io::Result<std::process::ExitStatus> {
        use std::os::unix::process::ExitStatusExt;
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.urls.push(self.url.take().expect("Missing settings URL"));
            if let Some(error) = &s.error {
                return Err(std::io::Error::other(error.clone()));
            }
            Ok(std::process::ExitStatus::from_raw(if s.opened {
                0
            } else {
                256
            }))
        })
    }
}
pub fn with_state<T>(state: State, f: impl FnOnce() -> T) -> (T, State) {
    struct Restore(Option<State>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STATE.with(|s| {
                s.replace(self.0.take().unwrap());
            });
        }
    }
    let old = STATE.with(|s| s.replace(state));
    let restore = Restore(Some(old));
    let result = f();
    let state = STATE.with(|s| s.borrow().clone());
    drop(restore);
    (result, state)
}
