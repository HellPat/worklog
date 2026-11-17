use super::*;
#[derive(Default)]
pub(crate) struct Canned {
    pub window_error: RefCell<Option<String>>,
    pub calls: RefCell<Vec<String>>,
    pub failure: RefCell<Option<String>>,
    pub login: Cell<i32>,
    pub silent: Cell<bool>,
    pub details: RefCell<Vec<PathBuf>>,
    #[cfg(test)]
    pub client: RefCell<Option<host::Client>>,
    #[cfg(test)]
    pub frames: RefCell<Vec<Box<dyn FnOnce(&mut Window, &mut App)>>>,
}
impl Canned {
    fn action(&self, call: String) -> anyhow::Result<()> {
        self.calls.borrow_mut().push(call);
        if let Some(error) = self.failure.borrow_mut().take() {
            anyhow::bail!(error);
        }
        Ok(())
    }
}
impl Effects for Canned {
    fn open_window(
        &self,
        options: WindowOptions,
        cx: &mut App,
        build: Box<dyn FnOnce(&mut Window, &mut App) -> Entity<Recorder>>,
    ) -> anyhow::Result<()> {
        if let Some(error) = self.window_error.borrow_mut().take() {
            anyhow::bail!(error);
        }
        Native.open_window(options, cx, build)
    }
    fn open_details(&self, path: &std::path::Path) -> anyhow::Result<()> {
        self.action("editor".into())?;
        self.details.borrow_mut().push(path.to_owned());
        Ok(())
    }
    #[cfg(test)]
    fn next_frame(&self, _: &Window, callback: Box<dyn FnOnce(&mut Window, &mut App)>) {
        self.frames.borrow_mut().push(callback);
    }
    fn poll_permissions(&self, permissions: &mut setup::Permissions, visible: bool) -> bool {
        if visible {
            self.calls.borrow_mut().push("poll-permissions".into());
        }
        permissions.poll(false)
    }
    fn on_air(&self) {
        self.calls.borrow_mut().push("on-air".into());
    }
    fn devices(&self, output: bool) -> anyhow::Result<Vec<String>> {
        self.action(format!("devices:{output}"))?;
        Ok(vec![audio_settings::SYSTEM_DEFAULT.into()])
    }
    #[cfg(test)]
    fn connect(&self, _: &std::path::Path) -> host::Client {
        self.calls.borrow_mut().push("connect".into());
        self.client
            .borrow_mut()
            .take()
            .unwrap_or_else(host::Client::disconnected)
    }
    fn request_microphone(&self) {
        self.calls.borrow_mut().push("microphone".into());
    }
    fn open_privacy(&self, pane: &str) -> anyhow::Result<()> {
        self.action(format!("privacy:{pane}"))
    }
    fn accessibility(&self, _: &mut activity::Capture) -> anyhow::Result<()> {
        self.action("accessibility".into())
    }
    fn test_device(&self, test: &mut device_test::Tests, output: bool, selected: String) {
        let result = self.action(format!("device:{output}:{selected}"));
        test.start_with(output, selected, move |output, _, _, levels| {
            result?;
            levels.update(false, &[0.1; 16]);
            Ok(if output {
                "Test sound played. Did you hear it in the selected output?"
            } else {
                "Microphone test finished. The meter responds to your voice."
            }
            .into())
        });
    }
    fn check_audio(&self, permissions: &mut setup::Permissions, selected: String) {
        let result = self.action(format!("check:{selected}"));
        let signal = !self.silent.get();
        permissions.check_system_audio_with(selected, move |_, _| {
            result?;
            Ok(Some(signal))
        });
    }
    fn set_login(&self, enabled: bool) -> anyhow::Result<()> {
        self.action(format!("login:{enabled}"))?;
        self.login.set(i32::from(enabled));
        Ok(())
    }
    fn login_status(&self) -> i32 {
        self.login.get()
    }
    fn open_login_settings(&self) {
        self.calls.borrow_mut().push("login-settings".into());
    }
    fn snapshot(&self, _: &mut Window) -> Option<image::RgbaImage> {
        self.calls.borrow_mut().push("snapshot".into());
        Some(image::RgbaImage::from_pixel(
            12,
            12,
            image::Rgba([90, 120, 150, 255]),
        ))
    }
}
