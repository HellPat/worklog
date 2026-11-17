//! The native application loop is a boundary, like CPAL and permission FFI.
//! Unit tests initialize the actual desktop root on GPUI TestPlatform.
use super::*;
thread_local! {static CALLS:RefCell<Vec<&'static str>>=const {RefCell::new(Vec::new())};}
pub(super) struct Application;
pub(super) fn application() -> Application {
    CALLS.with(|calls| calls.borrow_mut().push("application"));
    Application
}
impl Application {
    pub(super) fn with_assets(self, _: gpui_kit_assets::AllAssets) -> Self {
        CALLS.with(|calls| calls.borrow_mut().push("assets"));
        self
    }
    pub(super) fn run(self, initialize: Box<dyn FnOnce(&mut App)>) {
        CALLS.with(|calls| calls.borrow_mut().push("run"));
        assert!(
            crate::shutdown::install_quit_guard().is_err(),
            "Canned entry requires a rejected quit guard before native dependencies are constructed"
        );
        let context = gpui::TestAppContext::single();
        context.update(initialize);
        assert!(
            context.read(|app| app.windows()).is_empty(),
            "Entry test must defer before creating a native recorder"
        );
    }
}
pub(super) fn calls() -> Vec<&'static str> {
    CALLS.with(|calls| calls.borrow().clone())
}
