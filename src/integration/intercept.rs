//! "Open FindForge instead of Windows search" (experimental, off by default).
//!
//! How it works, and why it is limited the way it is:
//!
//! * FindForge listens for one thing all the time while the option is on:
//!   which window comes to the front (a WinEvent hook, no code goes into any
//!   other program).
//! * Only while Windows search (`SearchHost.exe`, `SearchApp.exe`,
//!   `SearchUI.exe`) or the Start menu (`StartMenuExperienceHost.exe`) is in
//!   front does it also watch the keyboard (a low-level keyboard hook, which
//!   Windows calls in FindForge's own process). It is removed as soon as they
//!   go away.
//! * The first character typed there is kept back, Windows search is closed,
//!   the popup opens, and the kept-back keys are typed again into the popup.
//!   Keys with Ctrl, Win or Alt pass through untouched and end the take-over
//!   for that time (so Start menu shortcuts keep working), as do keys
//!   Windows itself typed.
//! * If the popup does not get the keyboard within a moment, the keys are
//!   given back to whatever is in front, so nothing typed is lost.
//!
//! This module is the decision logic only (what to do on which event), so it
//! is unit-tested; `desktop` carries out the actions.

/// What kind of window is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    /// Windows search (Win+S, the search box or icon on the taskbar).
    Search,
    /// The Start menu.
    Start,
    /// FindForge's own popup.
    Popup,
    Other,
}

/// Classifies the program of the window in front by its file name.
pub fn classify(exe_path: &str) -> Front {
    let name = exe_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match name.as_str() {
        "searchhost.exe" | "searchapp.exe" | "searchui.exe" => Front::Search,
        "startmenuexperiencehost.exe" => Front::Start,
        _ => Front::Other,
    }
}

/// A key as seen by the hook: virtual-key code and up or down, and whether
/// Shift was held (so the character comes out the same when typed again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub vk: u16,
    pub down: bool,
    pub shift: bool,
}

/// Modifier state when a key arrives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
}

/// What the hook does with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Keep it back (it is typed again into the popup later).
    Swallow,
}

/// Something to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start watching the keyboard.
    Hook,
    /// Stop watching the keyboard.
    Unhook,
    /// Close this Windows search / Start window (handle).
    Close(isize, Front),
    /// Open the popup.
    ShowPopup,
    /// Type these keys again (into whatever has the keyboard now).
    Replay(Vec<Key>),
}

/// Milliseconds the popup may take to get the keyboard before the kept-back
/// keys are given back.
pub const HANDOVER_MS: u64 = 1500;

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Idle,
    /// Windows search or Start is in front; nothing typed yet.
    Watching {
        window: isize,
        front: Front,
    },
    /// The user used a shortcut there: leave it alone until it closes.
    Passive,
    /// Keys are being kept back for the popup.
    Handing {
        keys: Vec<Key>,
        started: u64,
        popup_shown: bool,
    },
}

/// The take-over logic. Times are milliseconds from any fixed start.
#[derive(Clone, Debug)]
pub struct Interceptor {
    state: State,
    enabled: bool,
    hooked: bool,
}

impl Default for Interceptor {
    fn default() -> Self {
        Interceptor {
            state: State::Idle,
            enabled: false,
            hooked: false,
        }
    }
}

/// Keys that type something (or Backspace while handing over).
pub fn is_typing_key(vk: u16) -> bool {
    matches!(vk, 0x20 | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

const VK_BACK: u16 = 0x08;
const VK_SHIFTS: [u16; 3] = [0x10, 0xA0, 0xA1];

impl Interceptor {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Is the keyboard hook supposed to be in place?
    pub fn hooked(&self) -> bool {
        self.hooked
    }

    /// Turns the feature on or off. Off undoes everything at once.
    pub fn set_enabled(&mut self, on: bool) -> Vec<Action> {
        self.enabled = on;
        if on {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let State::Handing { keys, .. } = std::mem::replace(&mut self.state, State::Idle) {
            if !keys.is_empty() {
                out.push(Action::Replay(complete(keys)));
            }
        }
        self.unhook(&mut out);
        out
    }

    fn hook(&mut self, out: &mut Vec<Action>) {
        if !self.hooked {
            self.hooked = true;
            out.push(Action::Hook);
        }
    }

    fn unhook(&mut self, out: &mut Vec<Action>) {
        if self.hooked {
            self.hooked = false;
            out.push(Action::Unhook);
        }
    }

    /// Another window came to the front.
    pub fn front_changed(&mut self, front: Front, window: isize, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        if !self.enabled {
            return out;
        }
        match front {
            Front::Search | Front::Start => {
                if let State::Handing {
                    popup_shown: true, ..
                } = self.state
                {
                    // Our popup lost to Windows search again: start over.
                    self.state = State::Idle;
                }
                match &self.state {
                    State::Handing { .. } => {
                        // Search took over from Start while keys are kept
                        // back; keep handing over (and close it too).
                        out.push(Action::Close(window, front));
                    }
                    _ => {
                        self.state = State::Watching { window, front };
                        self.hook(&mut out);
                    }
                }
            }
            Front::Popup | Front::Other => match &mut self.state {
                State::Handing {
                    popup_shown,
                    started,
                    ..
                } => {
                    if !*popup_shown {
                        *popup_shown = true;
                        *started = now;
                        out.push(Action::ShowPopup);
                    }
                }
                _ => {
                    self.state = State::Idle;
                    self.unhook(&mut out);
                }
            },
        }
        out
    }

    /// A key arrived at the hook. `injected` keys (typed by a program,
    /// including FindForge's own replay) always pass.
    pub fn key(
        &mut self,
        key: Key,
        mods: Mods,
        injected: bool,
        now: u64,
    ) -> (Verdict, Vec<Action>) {
        let mut out = Vec::new();
        if !self.enabled || injected {
            return (Verdict::Pass, out);
        }
        if VK_SHIFTS.contains(&key.vk) {
            return (Verdict::Pass, out);
        }
        let shortcut = mods.ctrl
            || mods.alt
            || mods.win
            || matches!(
                key.vk,
                0x12 | 0xA4 | 0xA5 | 0x11 | 0xA2 | 0xA3 | 0x5B | 0x5C
            );
        match &mut self.state {
            State::Idle | State::Passive => (Verdict::Pass, out),
            State::Watching { window, front } => {
                if shortcut {
                    self.state = State::Passive;
                    return (Verdict::Pass, out);
                }
                if key.down && is_typing_key(key.vk) && key.vk != 0x20 {
                    out.push(Action::Close(*window, *front));
                    self.state = State::Handing {
                        keys: vec![key],
                        started: now,
                        popup_shown: false,
                    };
                    (Verdict::Swallow, out)
                } else {
                    (Verdict::Pass, out)
                }
            }
            State::Handing { keys, .. } => {
                if shortcut {
                    return (Verdict::Pass, out);
                }
                if is_typing_key(key.vk) || key.vk == VK_BACK {
                    if keys.len() < 256 {
                        keys.push(key);
                    }
                    (Verdict::Swallow, out)
                } else {
                    (Verdict::Pass, out)
                }
            }
        }
    }

    /// The popup's search box has the keyboard: type the kept-back keys.
    pub fn popup_ready(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        if let State::Handing { keys, .. } = std::mem::replace(&mut self.state, State::Idle) {
            self.unhook(&mut out);
            out.push(Action::Replay(complete(keys)));
        }
        out
    }

    /// Called now and then: gives the keys back when the hand-over takes
    /// too long (Windows search did not close, or the popup never got the
    /// keyboard).
    pub fn tick(&mut self, now: u64) -> Vec<Action> {
        let mut out = Vec::new();
        if let State::Handing { started, .. } = &self.state {
            if now.saturating_sub(*started) > HANDOVER_MS {
                if let State::Handing { keys, .. } = std::mem::replace(&mut self.state, State::Idle)
                {
                    self.unhook(&mut out);
                    out.push(Action::Replay(complete(keys)));
                }
            }
        }
        out
    }

    /// Keys are being kept back right now.
    pub fn handing_over(&self) -> bool {
        matches!(self.state, State::Handing { .. })
    }
}

/// Adds the key-ups that are still missing, so no key stays "pressed" in
/// the program that receives the replay.
fn complete(mut keys: Vec<Key>) -> Vec<Key> {
    let mut down: Vec<u16> = Vec::new();
    for k in &keys {
        if k.down {
            if !down.contains(&k.vk) {
                down.push(k.vk);
            }
        } else {
            down.retain(|v| *v != k.vk);
        }
    }
    for vk in down {
        keys.push(Key {
            vk,
            down: false,
            shift: false,
        });
    }
    // Key-ups whose key-down went to Windows search are dropped.
    let mut seen: Vec<u16> = Vec::new();
    keys.retain(|k| {
        if k.down {
            seen.push(k.vk);
            true
        } else {
            seen.contains(&k.vk)
        }
    });
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(vk: u8) -> Key {
        Key {
            vk: vk as u16,
            down: true,
            shift: false,
        }
    }
    fn up(vk: u8) -> Key {
        Key {
            vk: vk as u16,
            down: false,
            shift: false,
        }
    }
    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        win: false,
    };

    fn on() -> Interceptor {
        let mut i = Interceptor::default();
        assert!(i.set_enabled(true).is_empty());
        i
    }

    #[test]
    fn classifies_programs() {
        assert_eq!(
            classify(
                r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe"
            ),
            Front::Search
        );
        assert_eq!(
            classify(r"C:\Windows\SystemApps\Microsoft.Windows.Search_cw5n1h2txyewy\SearchApp.exe"),
            Front::Search
        );
        assert_eq!(classify("searchui.exe"), Front::Search);
        assert_eq!(
            classify(
                r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\StartMenuExperienceHost.exe"
            ),
            Front::Start
        );
        assert_eq!(classify(r"C:\Windows\explorer.exe"), Front::Other);
        assert_eq!(classify(r"C:\Tools\MySearchHost.exe.bak"), Front::Other);
        assert_eq!(classify(""), Front::Other);
    }

    #[test]
    fn off_does_nothing() {
        let mut i = Interceptor::default();
        assert!(i.front_changed(Front::Search, 5, 0).is_empty());
        assert_eq!(i.key(down(b'A'), NONE, false, 0).0, Verdict::Pass);
        assert!(!i.hooked());
    }

    #[test]
    fn typing_in_windows_search_moves_to_the_popup() {
        let mut i = on();
        // Win+S: Windows search comes to the front; the keyboard is watched.
        assert_eq!(i.front_changed(Front::Search, 77, 0), vec![Action::Hook]);
        // Typing "Ab": A is kept back and search is closed.
        let (v, a) = i.key(down(b'A'), NONE, false, 10);
        assert_eq!(v, Verdict::Swallow);
        assert_eq!(a, vec![Action::Close(77, Front::Search)]);
        assert_eq!(i.key(up(b'A'), NONE, false, 20).0, Verdict::Swallow);
        let shifted = Key {
            vk: b'B' as u16,
            down: true,
            shift: true,
        };
        assert_eq!(i.key(shifted, NONE, false, 30).0, Verdict::Swallow);
        // Search closed: something else is in front; the popup opens.
        assert_eq!(
            i.front_changed(Front::Other, 0, 40),
            vec![Action::ShowPopup]
        );
        // More typing before the popup has the keyboard is kept too.
        assert_eq!(i.key(down(b'C'), NONE, false, 50).0, Verdict::Swallow);
        assert_eq!(i.front_changed(Front::Popup, 9, 60), vec![]);
        // The popup's box has the keyboard: everything is typed again, with
        // the missing key-ups added, and the hook goes.
        let a = i.popup_ready();
        assert_eq!(
            a,
            vec![
                Action::Unhook,
                Action::Replay(vec![
                    down(b'A'),
                    up(b'A'),
                    shifted,
                    down(b'C'),
                    up(b'B'),
                    up(b'C')
                ])
            ]
        );
        assert!(!i.hooked());
        assert!(!i.handing_over());
        // Now typing goes straight to the popup.
        assert_eq!(i.key(down(b'D'), NONE, false, 70).0, Verdict::Pass);
    }

    #[test]
    fn shortcuts_and_injected_keys_pass() {
        let mut i = on();
        i.front_changed(Front::Start, 3, 0);
        // Windows' own typing (or our replay) is never touched.
        assert_eq!(i.key(down(b'A'), NONE, true, 1).0, Verdict::Pass);
        // Arrow keys and Enter go to Start.
        assert_eq!(i.key(down(0x28), NONE, false, 2).0, Verdict::Pass);
        assert_eq!(i.key(down(0x0D), NONE, false, 2).0, Verdict::Pass);
        // A space alone does not start the take-over.
        assert_eq!(i.key(down(0x20), NONE, false, 2).0, Verdict::Pass);
        // Win+D while Start is open: left alone, also what follows.
        let win = Mods { win: true, ..NONE };
        assert_eq!(i.key(down(b'D'), win, false, 3).0, Verdict::Pass);
        assert_eq!(i.key(down(b'X'), NONE, false, 4).0, Verdict::Pass);
        // Start closes: back to idle and the hook goes.
        assert_eq!(i.front_changed(Front::Other, 0, 5), vec![Action::Unhook]);
        // Next time Start opens it works again.
        assert_eq!(i.front_changed(Front::Start, 3, 6), vec![Action::Hook]);
        // Pressing Alt alone (menu key) also hands Start back to Windows.
        assert_eq!(i.key(down(0xA4), NONE, false, 7).0, Verdict::Pass);
        assert_eq!(i.key(down(b'Q'), NONE, false, 8).0, Verdict::Pass);
    }

    #[test]
    fn keys_come_back_when_the_popup_does_not_appear() {
        let mut i = on();
        i.front_changed(Front::Search, 7, 0);
        i.key(down(b'Q'), NONE, false, 100);
        assert!(i.tick(500).is_empty());
        // Search never closed: after the time limit the key is typed again
        // where it was meant to go.
        assert_eq!(
            i.tick(100 + HANDOVER_MS + 1),
            vec![Action::Unhook, Action::Replay(vec![down(b'Q'), up(b'Q')])]
        );
        assert!(!i.handing_over());
        // And with the popup shown but never getting the keyboard.
        i.front_changed(Front::Search, 7, 5000);
        i.key(down(b'W'), NONE, false, 5000);
        assert_eq!(
            i.front_changed(Front::Other, 0, 5100),
            vec![Action::ShowPopup]
        );
        assert!(i.tick(5100 + HANDOVER_MS).is_empty());
        assert_eq!(
            i.tick(5100 + HANDOVER_MS + 1),
            vec![Action::Unhook, Action::Replay(vec![down(b'W'), up(b'W')])]
        );
    }

    #[test]
    fn turning_off_gives_keys_back_and_unhooks() {
        let mut i = on();
        i.front_changed(Front::Search, 7, 0);
        i.key(down(b'Z'), NONE, false, 1);
        assert_eq!(
            i.set_enabled(false),
            vec![Action::Replay(vec![down(b'Z'), up(b'Z')]), Action::Unhook]
        );
        assert!(!i.hooked());
        assert!(i.front_changed(Front::Search, 7, 2).is_empty());
    }

    #[test]
    fn start_handing_to_search_keeps_going() {
        let mut i = on();
        i.front_changed(Front::Start, 1, 0);
        i.key(down(b'N'), NONE, false, 1);
        // Windows search took over from Start before closing: close it too.
        assert_eq!(
            i.front_changed(Front::Search, 2, 2),
            vec![Action::Close(2, Front::Search)]
        );
        assert!(i.handing_over());
        // Search back in front after our popup showed: start over, watching.
        assert_eq!(i.front_changed(Front::Other, 0, 3), vec![Action::ShowPopup]);
        assert_eq!(i.front_changed(Front::Search, 2, 4), vec![]);
        assert!(!i.handing_over());
        assert!(i.hooked());
    }

    #[test]
    fn replays_drop_orphan_key_ups() {
        // The key-up of a key whose key-down went to Windows search.
        assert_eq!(
            complete(vec![up(b'A'), down(b'B')]),
            vec![down(b'B'), up(b'B')]
        );
    }
}
