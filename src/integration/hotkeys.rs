//! Hotkey text (`Ctrl+Alt+Space`), its parsing and formatting, and checks
//! for key combinations that Windows or other programs already use.
//!
//! Pure logic: nothing here talks to Windows, so it is all unit-tested.

/// Modifier flags, with the values `RegisterHotKey` expects.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

/// Suggested hotkey of the quick search popup. Ctrl+Alt+Space is free in a
/// standard Windows (Alt+Space is the window menu and, on recent Windows, a
/// Copilot / launcher key; Win+Alt+Space and Win+Alt+S are used by other
/// tools), and AltGr+Space types nothing on common keyboard layouts.
pub const DEFAULT_QUICK_HOTKEY: &str = "Ctrl+Alt+Space";

const VK_SPACE: u32 = 0x20;
const VK_F1: u32 = 0x70;

/// A parsed hotkey: modifier flags and a virtual-key code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub modifiers: u32,
    pub vk: u32,
}

/// Parses text such as `Ctrl+Alt+F`, `Win+Shift+S` or `Ctrl+F9`. At least one
/// of Ctrl / Alt / Win is required so a plain letter can never be captured.
pub fn parse_hotkey(text: &str) -> Option<Hotkey> {
    let mut modifiers = 0u32;
    let mut vk = None;
    for part in text.split('+') {
        let p = part.trim().to_uppercase();
        match p.as_str() {
            "CTRL" | "CONTROL" => modifiers |= MOD_CONTROL,
            "ALT" => modifiers |= MOD_ALT,
            "SHIFT" => modifiers |= MOD_SHIFT,
            "WIN" | "WINDOWS" => modifiers |= MOD_WIN,
            "SPACE" if vk.is_none() => vk = Some(VK_SPACE),
            key => {
                if vk.is_some() {
                    return None;
                }
                let bytes = key.as_bytes();
                vk = Some(if bytes.len() == 1 && bytes[0].is_ascii_alphanumeric() {
                    u32::from(bytes[0])
                } else {
                    let n: u32 = key.strip_prefix('F')?.parse().ok()?;
                    if !(1..=24).contains(&n) {
                        return None;
                    }
                    VK_F1 + n - 1
                });
            }
        }
    }
    if modifiers & (MOD_CONTROL | MOD_ALT | MOD_WIN) == 0 {
        return None;
    }
    Some(Hotkey { modifiers, vk: vk? })
}

/// The name of a key code that [`parse_hotkey`] understands.
pub fn key_name(vk: u32) -> Option<String> {
    match vk {
        VK_SPACE => Some("Space".into()),
        0x30..=0x39 | 0x41..=0x5A => Some(char::from(vk as u8).to_string()),
        v if (VK_F1..VK_F1 + 24).contains(&v) => Some(format!("F{}", v - VK_F1 + 1)),
        _ => None,
    }
}

impl Hotkey {
    /// The canonical text: `Ctrl+Alt+Shift+Win+Key`.
    pub fn text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.modifiers & MOD_CONTROL != 0 {
            parts.push("Ctrl".into());
        }
        if self.modifiers & MOD_ALT != 0 {
            parts.push("Alt".into());
        }
        if self.modifiers & MOD_SHIFT != 0 {
            parts.push("Shift".into());
        }
        if self.modifiers & MOD_WIN != 0 {
            parts.push("Win".into());
        }
        parts.push(key_name(self.vk).unwrap_or_else(|| format!("0x{:02X}", self.vk)));
        parts.join("+")
    }

    fn has(&self, m: u32) -> bool {
        self.modifiers & m != 0
    }

    /// Exactly these modifiers (Shift included in the comparison).
    fn only(&self, m: u32) -> bool {
        self.modifiers == m
    }

    fn is_letter(&self) -> bool {
        (0x41..=0x5A).contains(&self.vk)
    }

    fn is_digit(&self) -> bool {
        (0x30..=0x39).contains(&self.vk)
    }

    fn is_fkey(&self) -> bool {
        (VK_F1..VK_F1 + 24).contains(&self.vk)
    }
}

/// How bad a clash is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Worth knowing, works anyway.
    Note,
    /// Very likely taken, or it gets in the way of typing or of programs.
    Warning,
    /// Windows or FindForge itself keeps this combination: pick another.
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    pub severity: Severity,
    pub text: String,
}

fn clash(severity: Severity, text: impl Into<String>) -> Clash {
    Clash {
        severity,
        text: text.into(),
    }
}

/// Win+Alt+key combinations Windows itself uses (Game Bar, date and time,
/// microphone in calls, HDR).
const WIN_ALT_TAKEN: &[(u8, &str)] = &[
    (b'B', "turns HDR on or off"),
    (b'D', "shows the date and time"),
    (b'G', "records the last moments of a game"),
    (b'K', "mutes the microphone in calls"),
    (b'R', "starts a screen recording"),
    (b'T', "shows or hides the recording timer"),
    (b'M', "mutes the microphone in a recording"),
];

/// Win+Ctrl+key combinations Windows itself uses.
const WIN_CTRL_TAKEN: &[(u8, &str)] = &[
    (b'C', "turns colour filters on or off"),
    (b'D', "adds a virtual desktop"),
    (b'F', "searches for computers on a network"),
    (b'N', "opens Narrator settings"),
    (b'O', "opens the on-screen keyboard"),
    (b'Q', "opens Quick Assist"),
    (b'S', "starts speech recognition"),
];

/// Known uses of a key combination, most serious first.
///
/// `others` are FindForge's own other hotkeys, by what they do (for example
/// `("Show the main window", hotkey)`).
pub fn clashes(h: Hotkey, others: &[(&str, Hotkey)]) -> Vec<Clash> {
    let mut out = Vec::new();
    for (what, other) in others {
        if *other == h {
            out.push(clash(
                Severity::Blocked,
                format!("FindForge already uses {} for “{what}”.", h.text()),
            ));
        }
    }
    let (ctrl, alt, shift, win) = (
        h.has(MOD_CONTROL),
        h.has(MOD_ALT),
        h.has(MOD_SHIFT),
        h.has(MOD_WIN),
    );
    let key = h.vk;

    if win {
        if h.only(MOD_WIN) || h.only(MOD_WIN | MOD_SHIFT) {
            if h.is_letter() || h.is_digit() || key == VK_SPACE {
                out.push(clash(
                    Severity::Blocked,
                    "Windows keeps Win+letter, Win+digit and Win+Space shortcuts for itself (Win+S is Windows search, Win+E File Explorer, Win+Shift+S the snipping tool).",
                ));
            }
        } else if h.only(MOD_WIN | MOD_ALT) {
            if let Some((_, what)) = WIN_ALT_TAKEN.iter().find(|(k, _)| u32::from(*k) == key) {
                out.push(clash(
                    Severity::Blocked,
                    format!("Windows uses {} (it {what}).", h.text()),
                ));
            } else if key == VK_SPACE {
                out.push(clash(
                    Severity::Warning,
                    "Win+Alt+Space is the default key of a popular launcher (PowerToys Command Palette).",
                ));
            } else if key == u32::from(b'S') {
                out.push(clash(
                    Severity::Warning,
                    "Win+Alt+S is the default key of other search toolbars; if one is installed, it wins.",
                ));
            }
        } else if h.only(MOD_WIN | MOD_CONTROL) {
            if let Some((_, what)) = WIN_CTRL_TAKEN.iter().find(|(k, _)| u32::from(*k) == key) {
                out.push(clash(
                    Severity::Blocked,
                    format!("Windows uses {} (it {what}).", h.text()),
                ));
            }
        }
        if out.is_empty() {
            out.push(clash(
                Severity::Note,
                "Win shortcuts can be taken over by Windows updates; a combination with Ctrl+Alt is more future-proof.",
            ));
        }
        return out;
    }

    if ctrl && alt && !shift {
        if h.is_letter() || h.is_digit() {
            out.push(clash(
                Severity::Warning,
                format!(
                    "On many keyboard layouts AltGr works as Ctrl+Alt: {} may type a character (for example AltGr+E types €), which would stop working while the hotkey is on.",
                    h.text()
                ),
            ));
        }
        if key == u32::from(b'F') {
            out.push(clash(
                Severity::Note,
                "Ctrl+Alt+F is the suggested key for showing FindForge's main window.",
            ));
        }
    }
    if ctrl && alt && key == 0x2E {
        out.push(clash(Severity::Blocked, "Ctrl+Alt+Del belongs to Windows."));
    }
    if alt && !ctrl && !shift && key == VK_SPACE {
        out.push(clash(
            Severity::Blocked,
            "Alt+Space opens the window menu of every program, and recent Windows and PowerToys use it for their own launchers.",
        ));
    }
    if ctrl && !alt && key == VK_SPACE {
        out.push(clash(
            Severity::Warning,
            "Ctrl+Space and Ctrl+Shift+Space switch the input method for Chinese, Japanese and Korean, and many editors use them for suggestions.",
        ));
    }
    if !ctrl && alt && (h.is_letter() || h.is_digit()) {
        out.push(clash(
            Severity::Warning,
            "Alt+letter opens menus in most programs (Alt+F is the File menu).",
        ));
    }
    if ctrl && !alt && (h.is_letter() || h.is_digit()) {
        out.push(clash(
            Severity::Warning,
            format!(
                "Programs use {} for their own commands (Ctrl+S saves, Ctrl+Shift+T reopens a tab).",
                h.text()
            ),
        ));
    }
    if h.is_fkey() && !win {
        let f = key - VK_F1 + 1;
        if alt && !ctrl && f == 4 {
            out.push(clash(
                Severity::Blocked,
                "Alt+F4 closes the window in front.",
            ));
        } else if ctrl && !alt && f == 4 {
            out.push(clash(
                Severity::Warning,
                "Ctrl+F4 closes the tab or document in most programs.",
            ));
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.severity));
    out
}

/// The worst clash, if any.
pub fn worst(clashes: &[Clash]) -> Option<Severity> {
    clashes.iter().map(|c| c.severity).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hk(t: &str) -> Hotkey {
        parse_hotkey(t).unwrap_or_else(|| panic!("{t} should parse"))
    }

    #[test]
    fn parses_and_formats() {
        assert_eq!(
            parse_hotkey("Ctrl+Alt+F"),
            Some(Hotkey {
                modifiers: MOD_CONTROL | MOD_ALT,
                vk: b'F' as u32
            })
        );
        assert_eq!(
            parse_hotkey(" win + shift + f9 "),
            Some(Hotkey {
                modifiers: MOD_WIN | MOD_SHIFT,
                vk: 0x78
            })
        );
        assert_eq!(parse_hotkey("Alt+Space").map(|h| h.vk), Some(0x20));
        assert_eq!(parse_hotkey("control+windows+1").map(|h| h.vk), Some(0x31));
        assert_eq!(parse_hotkey("F"), None, "a modifier is required");
        assert_eq!(parse_hotkey("Shift+F"), None, "Shift alone is not enough");
        assert_eq!(parse_hotkey("Ctrl+"), None);
        assert_eq!(parse_hotkey("Ctrl+A+B"), None);
        assert_eq!(parse_hotkey("Ctrl+Space+Space"), None);
        assert_eq!(parse_hotkey("Ctrl+F25"), None);
        assert_eq!(parse_hotkey("Ctrl+F0"), None);
        assert_eq!(parse_hotkey("Ctrl+É"), None);
        assert_eq!(parse_hotkey(""), None);
        // Round trip, in canonical order whatever order was typed.
        for t in [
            "Ctrl+Alt+Space",
            "Ctrl+Alt+Shift+Win+F12",
            "Alt+Win+Q",
            "Ctrl+7",
            "Alt+Shift+Z",
        ] {
            assert_eq!(hk(t).text(), t);
        }
        assert_eq!(hk("shift+win+alt+ctrl+k").text(), "Ctrl+Alt+Shift+Win+K");
        assert_eq!(key_name(0x7B).as_deref(), Some("F12"));
        assert_eq!(key_name(0x0D), None);
    }

    #[test]
    fn the_default_is_free() {
        let h = hk(DEFAULT_QUICK_HOTKEY);
        let c = clashes(h, &[("Show the main window", hk("Ctrl+Alt+F"))]);
        assert!(c.is_empty(), "{c:?}");
    }

    #[test]
    fn windows_shortcuts_are_blocked() {
        for t in [
            "Win+S",
            "Win+E",
            "Win+Shift+S",
            "Win+1",
            "Win+Space",
            "Win+Alt+R",
            "Win+Alt+D",
            "Win+Ctrl+D",
            "Alt+Space",
            "Alt+F4",
            "Ctrl+Alt+Del",
        ] {
            let Some(h) = parse_hotkey(t).or_else(|| {
                // Del is not a key the text format takes; build it by hand.
                (t == "Ctrl+Alt+Del").then_some(Hotkey {
                    modifiers: MOD_CONTROL | MOD_ALT,
                    vk: 0x2E,
                })
            }) else {
                panic!("{t}")
            };
            assert_eq!(worst(&clashes(h, &[])), Some(Severity::Blocked), "{t}");
        }
    }

    #[test]
    fn risky_combinations_warn() {
        for t in [
            "Ctrl+Alt+E",
            "Ctrl+Alt+7",
            "Ctrl+Space",
            "Alt+F",
            "Ctrl+S",
            "Ctrl+Shift+T",
            "Win+Alt+S",
            "Win+Alt+Space",
            "Ctrl+F4",
        ] {
            assert_eq!(worst(&clashes(hk(t), &[])), Some(Severity::Warning), "{t}");
        }
        // Win combinations that Windows does not use are only a note.
        assert_eq!(worst(&clashes(hk("Win+Alt+Q"), &[])), Some(Severity::Note));
        assert_eq!(
            worst(&clashes(hk("Ctrl+Shift+Win+F"), &[])),
            Some(Severity::Note)
        );
        // Free ones.
        for t in [
            "Ctrl+Alt+Space",
            "Ctrl+Alt+F9",
            "Ctrl+Shift+F11",
            "Ctrl+Alt+Shift+Space",
        ] {
            assert!(clashes(hk(t), &[]).is_empty(), "{t}");
        }
    }

    #[test]
    fn own_hotkeys_clash() {
        let main = hk("Ctrl+Alt+F");
        let c = clashes(hk("ctrl+alt+f"), &[("Show the main window", main)]);
        assert_eq!(worst(&c), Some(Severity::Blocked));
        assert!(c[0].text.contains("Show the main window"), "{c:?}");
        // Worst first.
        assert!(c.windows(2).all(|w| w[0].severity >= w[1].severity));
    }
}
