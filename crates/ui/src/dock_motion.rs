//! Shared request and status for external window motion. The user's Windows
//! paint policy is a requirement, never something an animation overrides.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effect {
    #[default]
    Scale,
    Genie,
    Windows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preference {
    pub effect: Effect,
    pub observe_minimize: bool,
}

impl Preference {
    pub fn from_text(s: &str) -> Self {
        let mut lines = s.lines();
        let effect = match lines.next().map(str::trim) {
            Some("genie") => Effect::Genie,
            Some("windows") => Effect::Windows,
            _ => Effect::Scale,
        };
        Self {
            effect,
            observe_minimize: lines.any(|l| l.trim() == "observe-minimize"),
        }
    }

    pub fn as_text(self) -> &'static str {
        match (self.effect, self.observe_minimize) {
            (Effect::Scale, false) => "scale-when-safe\n",
            (Effect::Scale, true) => "scale-when-safe\nobserve-minimize\n",
            (Effect::Genie, false) => "genie\n",
            (Effect::Genie, true) => "genie\nobserve-minimize\n",
            (Effect::Windows, false) => "windows\n",
            (Effect::Windows, true) => "windows\nobserve-minimize\n",
        }
    }

    pub fn encoded(self) -> u8 {
        let effect = match self.effect {
            Effect::Scale => 0,
            Effect::Genie => 1,
            Effect::Windows => 2,
        };
        effect | (u8::from(self.observe_minimize) << 2)
    }

    pub fn decode(bits: u8) -> Self {
        let effect = match bits & 3 {
            1 => Effect::Genie,
            2 => Effect::Windows,
            _ => Effect::Scale,
        };
        Self {
            effect,
            observe_minimize: bits & 4 != 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Dock,
    MacRustMenu,
    ObservedMinimize,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Scale,
    Genie,
    OutsideDock,
    Preference,
    ReducedMotion,
    WindowsMotionOn,
    WindowsMotionUnknown,
    RendererUnavailable,
}

impl Route {
    pub fn choose(
        trigger: Trigger,
        preference: Preference,
        client_motion: bool,
        native_minimize_motion: Option<bool>,
        renderer_ready: bool,
    ) -> Self {
        if trigger == Trigger::Other
            || trigger == Trigger::ObservedMinimize
                && !(preference.observe_minimize && preference.effect == Effect::Genie)
        {
            Self::OutsideDock
        } else if preference.effect == Effect::Windows {
            Self::Preference
        } else if !client_motion {
            Self::ReducedMotion
        } else {
            match native_minimize_motion {
                Some(true) => Self::WindowsMotionOn,
                None => Self::WindowsMotionUnknown,
                Some(false) if !renderer_ready => Self::RendererUnavailable,
                Some(false) if preference.effect == Effect::Genie => Self::Genie,
                Some(false) => Self::Scale,
            }
        }
    }

    pub fn uses_effect(self) -> bool {
        matches!(self, Self::Scale | Self::Genie)
    }

    pub fn status(self, russian: bool) -> &'static str {
        let (ru, en) = match self {
            Self::Scale => (
                "Scale доступен для подходящих окон",
                "Scale available for eligible windows",
            ),
            Self::Genie => (
                "Genie: пробный режим для подходящих окон",
                "Genie: trial for eligible windows",
            ),
            Self::OutsideDock => (
                "Windows: действие не из Dock",
                "Windows: action is outside the Dock",
            ),
            Self::Preference => (
                "Windows: выбран штатный переход",
                "Windows: native transitions selected",
            ),
            Self::ReducedMotion => (
                "Общие эффекты анимации выключены",
                "Animation effects are off",
            ),
            Self::WindowsMotionOn => (
                "Windows: штатная анимация окон включена",
                "Windows: native window animation is on",
            ),
            Self::WindowsMotionUnknown => (
                "Windows: настройку анимации не удалось прочитать",
                "Windows: animation setting unreadable",
            ),
            Self::RendererUnavailable => (
                "Windows: визуализация недоступна",
                "Windows: renderer unavailable",
            ),
        };
        if russian { ru } else { en }
    }
}

#[cfg(test)]
mod tests {
    use super::{Effect, Preference, Route, Trigger};

    #[test]
    fn old_config_defaults_and_storage_round_trip() {
        assert_eq!(Preference::default(), Preference::from_text(""));
        assert_eq!(Preference::default().effect, Effect::Scale);
        assert!(!Preference::default().observe_minimize);
        for effect in [Effect::Windows, Effect::Scale, Effect::Genie] {
            for observe_minimize in [false, true] {
                let p = Preference {
                    effect,
                    observe_minimize,
                };
                assert_eq!(Preference::from_text(p.as_text()), p);
                assert_eq!(Preference::decode(p.encoded()), p);
            }
        }
    }

    #[test]
    fn windows_motion_and_reduced_motion_are_never_overridden() {
        for trigger in [
            Trigger::Other,
            Trigger::Dock,
            Trigger::MacRustMenu,
            Trigger::ObservedMinimize,
        ] {
            for effect in [Effect::Windows, Effect::Scale, Effect::Genie] {
                for observe_minimize in [false, true] {
                    let pref = Preference {
                        effect,
                        observe_minimize,
                    };
                    for motion in [false, true] {
                        for native in [None, Some(false), Some(true)] {
                            for renderer in [false, true] {
                                let route = Route::choose(trigger, pref, motion, native, renderer);
                                assert_eq!(
                                    route.uses_effect(),
                                    motion
                                        && native == Some(false)
                                        && renderer
                                        && (matches!(
                                            trigger,
                                            Trigger::Dock | Trigger::MacRustMenu
                                        ) && effect != Effect::Windows
                                            || trigger == Trigger::ObservedMinimize
                                                && effect == Effect::Genie
                                                && observe_minimize)
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn status_updates_from_the_same_decision_as_the_effect() {
        let p = Preference {
            effect: Effect::Genie,
            observe_minimize: false,
        };
        assert_eq!(
            Route::choose(Trigger::Dock, p, true, Some(false), true),
            Route::Genie
        );
        let reduced = Route::choose(Trigger::Dock, p, false, Some(false), true);
        assert_eq!(reduced, Route::ReducedMotion);
        assert!(reduced.status(false).contains("off"));
        let native = Route::choose(Trigger::Dock, p, true, Some(true), true);
        assert_eq!(native, Route::WindowsMotionOn);
        assert!(native.status(true).contains("Windows"));
        assert_eq!(
            Route::choose(Trigger::Dock, p, true, Some(false), false),
            Route::RendererUnavailable
        );
        assert_eq!(
            Route::choose(
                Trigger::Dock,
                Preference::default(),
                true,
                Some(false),
                true
            ),
            Route::Scale
        );
        assert_eq!(
            Route::choose(Trigger::ObservedMinimize, p, true, Some(false), true),
            Route::OutsideDock
        );
    }
}
