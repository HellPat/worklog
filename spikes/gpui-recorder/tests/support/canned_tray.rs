//! Unit backend for the tray SDK; creates no menu-bar item or native image.
use std::cell::{Cell, RefCell};
thread_local! { static FAILURE: Cell<u8> = const { Cell::new(0) }; }
pub fn fail_next(fault: u8) {
    FAILURE.set(fault);
}
fn check(fault: u8) -> std::io::Result<()> {
    if FAILURE.get() == fault {
        FAILURE.set(0);
        Err(std::io::Error::other("Canned tray error"))
    } else {
        Ok(())
    }
}
pub struct Icon {
    pub pixels: Vec<u8>,
}
impl Icon {
    pub fn from_rgba(pixels: Vec<u8>, width: u32, height: u32) -> std::io::Result<Self> {
        check(1)?;
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        Ok(Self { pixels })
    }
}
pub struct TrayIcon {
    pub icon: RefCell<Option<Icon>>,
    pub tooltip: RefCell<Option<String>>,
    pub icon_updates: Cell<usize>,
}
impl TrayIcon {
    pub fn set_icon(&self, icon: Option<Icon>) -> std::io::Result<()> {
        check(3)?;
        self.icon_updates.set(self.icon_updates.get() + 1);
        *self.icon.borrow_mut() = icon;
        Ok(())
    }
    pub fn set_tooltip(&self, tooltip: Option<&str>) -> std::io::Result<()> {
        check(4)?;
        *self.tooltip.borrow_mut() = tooltip.map(str::to_owned);
        Ok(())
    }
}
#[derive(Default)]
pub struct TrayIconBuilder {
    icon: Option<Icon>,
    tooltip: Option<String>,
}
impl TrayIconBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn with_tooltip(mut self, tooltip: &str) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }
    pub fn build(self) -> std::io::Result<TrayIcon> {
        check(2)?;
        Ok(TrayIcon {
            icon: RefCell::new(self.icon),
            tooltip: RefCell::new(self.tooltip),
            icon_updates: Cell::new(0),
        })
    }
}
