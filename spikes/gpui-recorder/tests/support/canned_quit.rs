use std::cell::Cell;
thread_local! {
    static INSTALL: Cell<i32> = const { Cell::new(0) };
    static REQUEST: Cell<i32> = const { Cell::new(0) };
    static ALLOWED: Cell<bool> = const { Cell::new(false) };
}
pub unsafe fn worklog_install_quit_guard() -> i32 {
    INSTALL.get()
}
pub unsafe fn worklog_take_quit_request() -> i32 {
    REQUEST.replace(0)
}
pub unsafe fn worklog_allow_exit() {
    ALLOWED.set(true);
}
pub fn exit_allowed() -> bool {
    ALLOWED.get()
}
pub fn request_quit() {
    REQUEST.set(1);
}
pub fn with_install_result<R>(code: i32, run: impl FnOnce() -> R) -> R {
    struct Restore(i32);
    impl Drop for Restore {
        fn drop(&mut self) {
            INSTALL.set(self.0);
        }
    }
    let _restore = Restore(INSTALL.replace(code));
    run()
}

#[test]
fn native_quit_adapter_reports_registration_failure_consumes_requests_and_allows_exit() {
    INSTALL.set(1);
    assert_eq!(
        super::install_quit_guard().unwrap_err().to_string(),
        "Could not defer application termination"
    );
    INSTALL.set(0);
    assert!(super::install_quit_guard().is_ok());
    assert!(!super::take_quit_request());
    REQUEST.set(2);
    assert!(super::take_quit_request());
    assert!(!super::take_quit_request());
    assert!(!ALLOWED.get());
    super::allow_exit();
    assert!(ALLOWED.replace(false));
}
