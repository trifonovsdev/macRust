//! App switcher decisions: what a keystroke means (run inside the low-level
//! hook, so only comparisons), which app comes next and the recently used order.

pub const VK_TAB: u32 = 0x09;
pub const VK_MENU: u32 = 0x12;
pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_LEFT: u32 = 0x25;
pub const VK_UP: u32 = 0x26;
pub const VK_RIGHT: u32 = 0x27;
pub const VK_DOWN: u32 = 0x28;
pub const VK_H: u32 = 0x48;
pub const VK_Q: u32 = 0x51;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Open { back: bool },
    Step { back: bool },
    Commit,
    Cancel,
    Quit,
    Minimize,
    /// Esc while Mission Control is open.
    CloseOverview,
}

#[derive(Clone, Copy, Default)]
pub struct KeyEvent {
    pub vk: u32,
    pub down: bool,
    /// LLKHF_ALTDOWN.
    pub alt: bool,
}

/// What the hook knows besides the event itself.
#[derive(Clone, Copy, Default)]
pub struct Env {
    pub enabled: bool,
    /// A full-screen app has the screen: Alt+Tab is left to Windows.
    pub fullscreen: bool,
    /// Mission Control is up.
    pub overview: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Verdict {
    pub swallow: bool,
    pub cmd: Option<Cmd>,
    /// Inject a key that means nothing, so the app that saw Alt go down does
    /// not take its release for a lone Alt press (menu bar) and Alt+Shift
    /// does not switch the input language.
    pub mask: bool,
}

#[derive(Default)]
pub struct Keys {
    pub active: bool,
    /// Keys whose press was taken, so their release is taken too.
    taken: [u64; 4],
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x14 | 0xA0..=0xA5 | VK_LWIN | VK_RWIN)
}

impl Keys {
    fn take(&mut self, vk: u32, on: bool) -> bool {
        let (i, bit) = ((vk as usize / 64) % 4, 1u64 << (vk % 64));
        let was = self.taken[i] & bit != 0;
        if on {
            self.taken[i] |= bit;
        } else {
            self.taken[i] &= !bit;
        }
        was
    }

    pub fn event(&mut self, e: KeyEvent, env: Env) -> Verdict {
        let pass = Verdict::default();
        let alt_key = matches!(e.vk, VK_MENU | 0xA4 | 0xA5);
        if !e.down {
            if self.take(e.vk, false) {
                return Verdict { swallow: true, ..pass };
            }
            // Alt itself passes through: the app saw it go down.
            if self.active && alt_key {
                self.active = false;
                return Verdict { cmd: Some(Cmd::Commit), ..pass };
            }
            return pass;
        }
        // A new press: forget a release that never arrived.
        self.take(e.vk, false);
        let taken = |keys: &mut Keys, cmd, mask| {
            keys.take(e.vk, true);
            Verdict { swallow: true, cmd, mask }
        };
        if self.active {
            if alt_key || is_modifier(e.vk) {
                return pass;
            }
            if !e.alt {
                // The release of Alt was missed (secure desktop, elevated window).
                self.active = false;
                return Verdict { cmd: Some(Cmd::Commit), ..pass };
            }
            let cmd = match e.vk {
                VK_TAB => Cmd::Step { back: env.shift },
                VK_RIGHT => Cmd::Step { back: false },
                VK_LEFT => Cmd::Step { back: true },
                VK_Q => Cmd::Quit,
                VK_H => Cmd::Minimize,
                VK_ESCAPE => {
                    self.active = false;
                    Cmd::Cancel
                }
                VK_UP | VK_DOWN => return taken(self, None, true),
                _ => return pass,
            };
            return taken(self, Some(cmd), true);
        }
        // Ctrl+Alt+Tab and AltGr (which holds Ctrl) stay with Windows.
        if e.vk == VK_TAB && e.alt && !env.ctrl && !env.win && env.enabled && !env.fullscreen {
            self.active = true;
            return taken(self, Some(Cmd::Open { back: env.shift }), true);
        }
        if env.overview && !env.ctrl && !env.win && !e.alt && !is_modifier(e.vk) {
            // Nothing may be typed into the window hidden behind the overview.
            let cmd = (e.vk == VK_ESCAPE).then_some(Cmd::CloseOverview);
            return taken(self, cmd, false);
        }
        pass
    }
}

/// The open switcher: apps in recently used order and the selected one.
#[derive(Debug, PartialEq)]
pub struct Session {
    pub apps: Vec<String>,
    pub selected: usize,
}

impl Session {
    /// `front` is the app in front now, if any: the first Tab goes past it.
    pub fn new(apps: Vec<String>, front: Option<&str>, back: bool) -> Self {
        let n = apps.len();
        let selected = if n < 2 {
            0
        } else if back {
            n - 1
        } else {
            usize::from(apps.first().map(String::as_str) == front)
        };
        Self { apps, selected }
    }

    pub fn step(&mut self, back: bool) {
        let n = self.apps.len();
        if n > 0 {
            self.selected = (self.selected + if back { n - 1 } else { 1 }) % n;
        }
    }

    pub fn current(&self) -> Option<&str> {
        self.apps.get(self.selected).map(String::as_str)
    }

    /// Drops apps that are gone; the selection stays on its app, or on the one
    /// that moved into its place.
    pub fn retain(&mut self, alive: impl Fn(&str) -> bool) -> bool {
        let before = self.apps.len();
        let ahead = self.apps.iter().take(self.selected).filter(|a| alive(a)).count();
        self.apps.retain(|a| alive(a));
        self.selected = ahead.min(self.apps.len().saturating_sub(1));
        before != self.apps.len()
    }
}

/// App keys, most recently in front first.
#[derive(Default)]
pub struct Mru(Vec<String>);

impl Mru {
    pub fn touch(&mut self, key: &str) {
        self.0.retain(|k| k != key);
        self.0.insert(0, key.to_string());
        self.0.truncate(128);
    }

    /// The running apps (given front to back), recently used ones first; apps
    /// never seen in front follow in their stacking order.
    pub fn order(&self, stacked: &[String]) -> Vec<String> {
        let mut out: Vec<String> = self.0.iter().filter(|k| stacked.contains(k)).cloned().collect();
        for k in stacked {
            if !out.contains(k) {
                out.push(k.clone());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env { enabled: true, ..Env::default() }
    }

    fn down(vk: u32, alt: bool) -> KeyEvent {
        KeyEvent { vk, down: true, alt }
    }

    fn up(vk: u32) -> KeyEvent {
        KeyEvent { vk, down: false, alt: false }
    }

    #[test]
    fn alt_tab_opens_steps_and_commits_on_alt_release() {
        let mut k = Keys::default();
        assert_eq!(k.event(down(0xA4, true), env()), Verdict::default());
        let v = k.event(down(VK_TAB, true), env());
        assert_eq!(v, Verdict { swallow: true, cmd: Some(Cmd::Open { back: false }), mask: true });
        assert!(k.event(up(VK_TAB), env()).swallow);
        assert_eq!(k.event(down(VK_TAB, true), Env { shift: true, ..env() }).cmd, Some(Cmd::Step { back: true }));
        let v = k.event(up(0xA4), env());
        assert_eq!(v, Verdict { swallow: false, cmd: Some(Cmd::Commit), mask: false });
        assert!(!k.active);
        // The Tab still held is released after Alt: still ours.
        assert!(k.event(up(VK_TAB), env()).swallow);
    }

    #[test]
    fn keys_inside_a_session() {
        let mut k = Keys::default();
        k.event(down(VK_TAB, true), env());
        for (vk, cmd) in [
            (VK_RIGHT, Cmd::Step { back: false }),
            (VK_LEFT, Cmd::Step { back: true }),
            (VK_Q, Cmd::Quit),
            (VK_H, Cmd::Minimize),
        ] {
            assert_eq!(k.event(down(vk, true), env()).cmd, Some(cmd));
            assert!(k.event(up(vk), env()).swallow);
        }
        // Shift itself passes, other letters too.
        assert_eq!(k.event(down(0xA0, true), env()), Verdict::default());
        assert_eq!(k.event(down(0x41, true), env()), Verdict::default());
        assert_eq!(k.event(down(VK_ESCAPE, true), env()).cmd, Some(Cmd::Cancel));
        // Cancelled: releasing Alt does nothing.
        assert_eq!(k.event(up(0xA4), env()), Verdict::default());
    }

    #[test]
    fn leaves_windows_its_own_shortcuts() {
        for e in [
            Env { ctrl: true, ..env() },
            Env { win: true, ..env() },
            Env { fullscreen: true, ..env() },
            Env { enabled: false, ..env() },
        ] {
            let mut k = Keys::default();
            assert_eq!(k.event(down(VK_TAB, true), e), Verdict::default());
            assert!(!k.active);
        }
        // Plain Tab and Q are typing.
        let mut k = Keys::default();
        assert_eq!(k.event(down(VK_TAB, false), env()), Verdict::default());
        assert_eq!(k.event(down(VK_Q, false), env()), Verdict::default());
    }

    #[test]
    fn a_missed_alt_release_ends_the_session() {
        let mut k = Keys::default();
        k.event(down(VK_TAB, true), env());
        let v = k.event(down(VK_Q, false), env());
        assert_eq!(v, Verdict { swallow: false, cmd: Some(Cmd::Commit), mask: false });
        assert!(!k.active);
        // And a release missed for a taken key does not eat a later one.
        let v = k.event(down(VK_TAB, false), env());
        assert!(!v.swallow);
        assert!(!k.event(up(VK_TAB), env()).swallow);
    }

    #[test]
    fn overview_takes_typing_and_esc_but_not_shortcuts() {
        let e = Env { overview: true, ..env() };
        let mut k = Keys::default();
        assert_eq!(k.event(down(VK_ESCAPE, false), e), Verdict { swallow: true, cmd: Some(Cmd::CloseOverview), mask: false });
        assert!(k.event(up(VK_ESCAPE), env()).swallow);
        assert_eq!(k.event(down(0x41, false), e), Verdict { swallow: true, cmd: None, mask: false });
        assert!(!k.event(down(VK_UP, false), Env { ctrl: true, ..e }).swallow);
        assert!(!k.event(down(0xA2, false), e).swallow);
        assert_eq!(k.event(down(VK_TAB, true), e).cmd, Some(Cmd::Open { back: false }));
    }

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn selection_starts_at_the_previous_app_and_wraps() {
        let mut s = Session::new(keys(&["a", "b", "c"]), Some("a"), false);
        assert_eq!(s.current(), Some("b"));
        s.step(false);
        s.step(false);
        assert_eq!(s.current(), Some("a"));
        s.step(true);
        assert_eq!(s.current(), Some("c"));
        assert_eq!(Session::new(keys(&["a", "b", "c"]), Some("a"), true).current(), Some("c"));
        // On the desktop the first Tab goes to the last used app.
        assert_eq!(Session::new(keys(&["a", "b"]), None, false).current(), Some("a"));
        assert_eq!(Session::new(keys(&["a"]), Some("a"), false).current(), Some("a"));
        assert_eq!(Session::new(Vec::new(), None, false).current(), None);
    }

    #[test]
    fn a_quit_app_drops_out_without_losing_the_place() {
        let mut s = Session { apps: keys(&["a", "b", "c", "d"]), selected: 2 };
        assert!(s.retain(|k| k != "c"));
        assert_eq!(s.current(), Some("d"));
        assert!(s.retain(|k| k != "a"));
        assert_eq!(s.current(), Some("d"));
        assert!(s.retain(|k| k != "d"));
        assert_eq!(s.current(), Some("b"));
        assert!(!s.retain(|_| true));
    }

    #[test]
    fn recently_used_order() {
        let mut m = Mru::default();
        for k in ["a", "b", "c", "a"] {
            m.touch(k);
        }
        assert_eq!(m.order(&keys(&["d", "b", "a", "e"])), keys(&["a", "b", "d", "e"]));
        assert_eq!(Mru::default().order(&keys(&["x", "y"])), keys(&["x", "y"]));
    }
}
