//! macOS effects. The permission state machine and GUI own no OS calls.
use anyhow::Result;
#[cfg(test)]
#[path = "../tests/support/canned_permissions.rs"]
mod canned;
#[cfg(test)]
use canned::{
    Command, idle_seconds as worklog_computer_idle_seconds, login_status as worklog_login_status,
    microphone_status as worklog_microphone_permission,
    open_login_settings as worklog_open_login_settings,
    request_microphone as worklog_request_microphone_permission,
    set_login_item as worklog_set_login_item,
};
#[cfg(test)]
pub(crate) use canned::{State, with_state};
#[cfg(not(test))]
use std::process::Command;
#[cfg(not(test))]
unsafe extern "C" {
    fn worklog_microphone_permission() -> i32;
    fn worklog_request_microphone_permission();
    fn worklog_login_status() -> i32;
    fn worklog_set_login_item(enabled: i32) -> i32;
    fn worklog_open_login_settings();
    fn worklog_computer_idle_seconds() -> f64;
    fn worklog_exclude_spotify_audio() -> i32;
}
pub fn exclude_spotify_audio() -> Result<()> {
    #[cfg(not(test))]
    let status = unsafe { worklog_exclude_spotify_audio() };
    #[cfg(test)]
    let status = 0;
    anyhow::ensure!(
        status == 0,
        "Core Audio music exclusion failed (OSStatus {status})"
    );
    Ok(())
}

#[cfg(test)]
mod audio_exclusion_policy_tests {
    unsafe extern "C" {
        fn worklog_audio_bundle_is_excluded(value: *const std::ffi::c_char) -> i32;
    }
    #[test]
    fn native_policy_excludes_spotify_and_helpers_but_preserves_browser_calls() {
        for (bundle, excluded) in [
            ("com.spotify.client", true),
            ("com.spotify.client.helper", true),
            ("com.spotify.client.helper.renderer", true),
            ("com.spotify.client-other", false),
            ("com.google.Chrome", false),
            ("org.mozilla.firefox", false),
            ("us.zoom.xos", false),
            ("", false),
        ] {
            let value = std::ffi::CString::new(bundle).unwrap();
            assert_eq!(
                unsafe { worklog_audio_bundle_is_excluded(value.as_ptr()) } != 0,
                excluded,
                "{bundle}"
            );
        }
        assert_eq!(
            unsafe { worklog_audio_bundle_is_excluded(std::ptr::null()) },
            0
        );
    }
}
pub fn microphone_status() -> i32 {
    unsafe { worklog_microphone_permission() }
}
pub fn request_microphone() {
    unsafe { worklog_request_microphone_permission() }
}
pub fn login_status() -> i32 {
    unsafe { worklog_login_status() }
}
pub fn set_login_item(enabled: i32) -> i32 {
    unsafe { worklog_set_login_item(enabled) }
}
pub fn open_login_settings() {
    unsafe { worklog_open_login_settings() }
}
pub fn idle_seconds() -> f64 {
    unsafe { worklog_computer_idle_seconds() }
}
pub fn open(url: &str) -> Result<bool> {
    Ok(Command::new("/usr/bin/open").arg(url).status()?.success())
}
pub fn open_path(path: &std::path::Path) -> Result<bool> {
    Ok(Command::new("/usr/bin/open")
        .arg(path.as_os_str())
        .status()?
        .success())
}
