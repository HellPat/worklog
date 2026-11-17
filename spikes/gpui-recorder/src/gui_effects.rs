//! GUI side effects are ports; native and canned adapters share the same view.
use super::*;
pub(super) trait Effects {
    fn account_photo(&self) -> Option<std::sync::mpsc::Receiver<Option<image::RgbaImage>>> {
        None
    }
    fn open_window(
        &self,
        options: WindowOptions,
        cx: &mut App,
        build: Box<dyn FnOnce(&mut Window, &mut App) -> Entity<Recorder>>,
    ) -> anyhow::Result<()> {
        gpui::open_window(options, cx, build).map(|_| ())
    }
    fn next_frame(&self, window: &Window, callback: Box<dyn FnOnce(&mut Window, &mut App)>) {
        window.on_next_frame(callback);
    }
    fn devices(&self, output: bool) -> anyhow::Result<Vec<String>> {
        audio_settings::devices(output)
    }
    fn connect(&self, path: &std::path::Path) -> host::Client {
        host::Client::new(path)
    }
    fn poll_permissions(&self, permissions: &mut setup::Permissions, visible: bool) -> bool {
        permissions.poll(visible)
    }
    fn on_air(&self) {
        recording::play_on_air();
    }
    fn request_microphone(&self);
    fn open_privacy(&self, pane: &str) -> anyhow::Result<()>;
    fn accessibility(&self, capture: &mut activity::Capture) -> anyhow::Result<()>;
    fn test_device(&self, test: &mut device_test::Tests, output: bool, selected: String);
    fn check_audio(&self, permissions: &mut setup::Permissions, selected: String);
    fn set_login(&self, enabled: bool) -> anyhow::Result<()>;
    fn login_status(&self) -> i32;
    fn open_login_settings(&self);
    fn open_details(&self, path: &std::path::Path) -> anyhow::Result<()>;
    fn snapshot(&self, window: &mut Window) -> Option<image::RgbaImage>;
}
pub(super) struct Native;
impl Effects for Native {
    fn account_photo(&self) -> Option<std::sync::mpsc::Receiver<Option<image::RgbaImage>>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read_account_photo());
        });
        Some(rx)
    }

    fn open_details(&self, path: &std::path::Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::platform_os::open_path(path)?,
            "Could not open default editor"
        );
        Ok(())
    }
    fn request_microphone(&self) {
        setup::request_microphone();
    }
    fn open_privacy(&self, pane: &str) -> anyhow::Result<()> {
        setup::open_privacy(pane)
    }
    fn accessibility(&self, capture: &mut activity::Capture) -> anyhow::Result<()> {
        capture.request_accessibility()
    }
    fn test_device(&self, test: &mut device_test::Tests, output: bool, selected: String) {
        test.start(output, selected);
    }
    fn check_audio(&self, permissions: &mut setup::Permissions, selected: String) {
        permissions.check_system_audio(selected);
    }
    fn set_login(&self, enabled: bool) -> anyhow::Result<()> {
        startup::set_login(enabled)
    }
    fn login_status(&self) -> i32 {
        startup::login_status()
    }
    fn open_login_settings(&self) {
        startup::open_login_settings();
    }
    fn snapshot(&self, window: &mut Window) -> Option<image::RgbaImage> {
        window.render_to_image().ok()
    }
}

#[cfg(feature = "test-support")]
#[path = "../tests/support/canned_gui_effects.rs"]
mod canned;
#[cfg(feature = "test-support")]
pub(super) use canned::Canned;

#[cfg(not(test))]
fn read_account_photo() -> Option<image::RgbaImage> {
    unsafe extern "C" {
        fn worklog_account_photo(length: *mut usize) -> *mut u8;
        fn worklog_free_account_photo(bytes: *mut u8);
    }
    unsafe {
        let mut length = 0;
        let bytes = worklog_account_photo(&mut length);
        if bytes.is_null() {
            return None;
        }
        let decoded = image::load_from_memory(std::slice::from_raw_parts(bytes, length));
        worklog_free_account_photo(bytes);
        decoded.ok().map(|image| image.thumbnail(64, 64).to_rgba8())
    }
}
#[cfg(test)]
fn read_account_photo() -> Option<image::RgbaImage> {
    None
}
