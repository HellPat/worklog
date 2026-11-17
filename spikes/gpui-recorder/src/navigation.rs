//! Screen transitions consume the old state, as in Cliffle's typestate pattern.
//! The runtime enum only selects which typed screen GPUI renders.
//!
//! Settings has no workspace operations:
//! ```compile_fail
//! use team_up_gpui_spike::navigation::DayScreen;
//! let settings = DayScreen::default().settings();
//! settings.start_span();
//! ```
#[derive(Default, Debug, PartialEq)]
pub struct DayScreen;
#[derive(Debug, PartialEq)]
pub struct StartScreen;
#[derive(Debug, PartialEq)]
pub struct RefineScreen;
#[derive(Debug, PartialEq)]
pub struct SettingsScreen {
    return_to: Workspace,
}
impl DayScreen {
    pub fn start_span(self) -> StartScreen {
        StartScreen
    }
    pub fn refine(self) -> RefineScreen {
        RefineScreen
    }
    pub fn settings(self) -> SettingsScreen {
        SettingsScreen {
            return_to: Workspace::Day(self),
        }
    }
}
impl StartScreen {
    pub fn begin(self) -> DayScreen {
        DayScreen
    }
    pub fn settings(self) -> SettingsScreen {
        SettingsScreen {
            return_to: Workspace::Start(self),
        }
    }
}
impl RefineScreen {
    pub fn finish(self) -> DayScreen {
        DayScreen
    }
    pub fn settings(self) -> SettingsScreen {
        SettingsScreen {
            return_to: Workspace::Refine(self),
        }
    }
}
impl SettingsScreen {
    pub fn close(self) -> Workspace {
        self.return_to
    }
}
#[derive(Debug, PartialEq)]
pub enum Workspace {
    Day(DayScreen),
    Start(StartScreen),
    Refine(RefineScreen),
}
#[derive(Debug, PartialEq)]
enum SetupReturn {
    Workspace(Workspace),
    Settings(SettingsScreen),
}
#[derive(Debug, PartialEq)]
pub struct SetupScreen {
    return_to: SetupReturn,
}
#[derive(Debug, PartialEq)]
pub enum Navigation {
    Workspace(Workspace),
    Settings(SettingsScreen),
    Setup(SetupScreen),
}
impl Default for Navigation {
    fn default() -> Self {
        Self::Workspace(Workspace::Day(DayScreen))
    }
}
impl Navigation {
    pub fn is_setup(&self) -> bool {
        matches!(self, Self::Setup(_))
    }
    pub fn open_setup(&mut self) {
        *self = match std::mem::take(self) {
            Self::Workspace(s) => Self::Setup(SetupScreen {
                return_to: SetupReturn::Workspace(s),
            }),
            Self::Settings(s) => Self::Setup(SetupScreen {
                return_to: SetupReturn::Settings(s),
            }),
            setup => setup,
        };
    }

    pub fn is_settings(&self) -> bool {
        matches!(self, Self::Settings(_))
    }
    pub fn is_starting(&self) -> bool {
        matches!(self, Self::Workspace(Workspace::Start(_)))
    }
    pub fn is_refining(&self) -> bool {
        matches!(self, Self::Workspace(Workspace::Refine(_)))
    }
    pub fn open_settings(&mut self) {
        *self = match std::mem::take(self) {
            Self::Workspace(Workspace::Day(s)) => Self::Settings(s.settings()),
            Self::Workspace(Workspace::Start(s)) => Self::Settings(s.settings()),
            Self::Workspace(Workspace::Refine(s)) => Self::Settings(s.settings()),
            settings => settings,
        };
    }
    pub fn back(&mut self) {
        *self = match std::mem::take(self) {
            Self::Setup(s) => match s.return_to {
                SetupReturn::Workspace(w) => Self::Workspace(w),
                SetupReturn::Settings(settings) => Self::Settings(settings),
            },
            Self::Settings(s) => Self::Workspace(s.close()),
            Self::Workspace(Workspace::Start(s)) => Self::Workspace(Workspace::Day(s.begin())),
            Self::Workspace(Workspace::Refine(s)) => Self::Workspace(Workspace::Day(s.finish())),
            day => day,
        };
    }
    pub fn start(&mut self) {
        *self = match std::mem::take(self) {
            Self::Workspace(Workspace::Day(day)) => {
                Self::Workspace(Workspace::Start(day.start_span()))
            }
            other => other,
        };
    }
    pub fn refine(&mut self) {
        *self = match std::mem::take(self) {
            Self::Workspace(Workspace::Day(day)) => {
                Self::Workspace(Workspace::Refine(day.refine()))
            }
            other => other,
        };
    }
    pub fn show_day(&mut self) {
        *self = Self::default();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_returns_to_the_screen_that_opened_it() {
        let mut nav = Navigation::default();
        nav.open_setup();
        assert!(nav.is_setup());
        nav.start();
        nav.refine();
        assert!(nav.is_setup());
        nav.back();
        assert_eq!(nav, Navigation::default());
        nav.open_settings();
        nav.open_setup();
        assert!(nav.is_setup());
        nav.back();
        assert!(nav.is_settings());
        nav.back();
        assert_eq!(nav, Navigation::default());
    }

    #[test]
    fn settings_restores_each_workspace_without_allowing_start() {
        for workspace in [
            Workspace::Day(DayScreen),
            Workspace::Start(StartScreen),
            Workspace::Refine(RefineScreen),
        ] {
            let mut nav = Navigation::Workspace(workspace);
            let starting = nav.is_starting();
            let refining = nav.is_refining();
            nav.open_settings();
            nav.start();
            nav.refine();
            assert!(nav.is_settings());
            nav.back();
            assert_eq!(nav.is_starting(), starting);
            assert_eq!(nav.is_refining(), refining);
        }
    }
}

#[cfg(test)]
mod transition_contracts {
    use super::*;
    #[test]
    fn repeated_navigation_preserves_return_targets_and_workspace_transitions() {
        let mut nav = Navigation::default();
        nav.back();
        assert_eq!(nav, Navigation::default());
        nav.start();
        assert!(nav.is_starting());
        nav.start();
        assert!(nav.is_starting());
        nav.refine();
        assert!(nav.is_starting());
        nav.open_settings();
        nav.open_settings();
        assert!(nav.is_settings());
        nav.back();
        assert!(nav.is_starting());
        nav.back();
        assert_eq!(nav, Navigation::default());
        nav.refine();
        assert!(nav.is_refining());
        nav.refine();
        assert!(nav.is_refining());
        nav.open_settings();
        nav.open_setup();
        nav.open_setup();
        nav.open_settings();
        assert!(nav.is_setup());
        nav.back();
        assert!(nav.is_settings());
        nav.back();
        assert!(nav.is_refining());
        nav.back();
        assert_eq!(nav, Navigation::default());
    }
}
