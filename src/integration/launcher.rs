//! The launcher mode (`FindForge.exe --popup [--in <folder>]`): what a
//! taskbar button, a Start menu shortcut or Explorer's "Search with
//! FindForge" runs. It hands the request to the running FindForge (which
//! shows its popup at once) and exits; if FindForge is not running, it
//! starts it.
//!
//! Pure helpers; the message itself is sent in `desktop`.

/// Marks a popup request sent between two FindForge processes.
const POPUP_TAG: &str = "findforge-popup";
/// `dwData` of the `WM_COPYDATA` message ("FFQS").
pub const COPYDATA_KIND: usize = 0x4646_5153;

/// A request to show the quick search popup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PopupRequest {
    /// Search only in this folder (Explorer's menu).
    pub scope: Option<String>,
}

/// Reads `--popup` and `--in <folder>` from the command line.
pub fn from_args(args: &[String]) -> Option<PopupRequest> {
    if !args.iter().any(|a| a == "--popup") {
        return None;
    }
    let scope = args
        .iter()
        .position(|a| a == "--in")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| normalize_scope(s));
    Some(PopupRequest { scope })
}

/// Cleans a folder handed over by Explorer.
///
/// `"%V"` for a drive is `"C:\"`; the standard command-line rules read the
/// `\"` at its end as an escaped quote, which arrives as `C:"`. That is
/// turned back into `C:\`. Trailing separators go (except on a drive root),
/// and anything that is not an absolute local or network path is refused.
pub fn normalize_scope(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_string();
    if s.ends_with('"') {
        s.pop();
        s.push('\\');
    }
    let s = s.trim_matches('"').replace('/', "\\");
    let bytes = s.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let unc = s.starts_with("\\\\") && s.len() > 2;
    if !(drive || unc) || s.contains('"') || s.contains('\0') {
        return None;
    }
    if drive && bytes.len() > 2 && bytes[2] != b'\\' {
        // "C:folder" is relative to the drive's current folder.
        return None;
    }
    let mut s = s.trim_end_matches('\\').to_string();
    if drive && s.len() == 2 {
        s.push('\\');
    }
    if s.len() <= 2 {
        return None;
    }
    // "C:\" stays a root; uppercase the drive letter.
    if drive {
        let mut c = s.chars();
        let letter = c.next().unwrap_or('C').to_ascii_uppercase();
        s = format!("{letter}{}", c.as_str());
    }
    Some(s)
}

/// The search term that keeps results inside a folder (and its subfolders):
/// `path:"C:\Projects\"`. A drive root matches the whole drive.
pub fn scope_term(folder: &str) -> String {
    let mut f = folder.trim_end_matches('\\').to_string();
    f.push('\\');
    format!("path:\"{f}\"")
}

/// The folder's own name for display (`Projects`, or `C:\` for a root).
pub fn scope_label(folder: &str) -> String {
    let t = folder.trim_end_matches('\\');
    match t.rsplit_once('\\') {
        Some((_, name)) if !name.is_empty() && t.len() > 2 => name.to_string(),
        _ => format!("{t}\\"),
    }
}

/// Encodes a request for `WM_COPYDATA` (UTF-16, no terminator).
pub fn encode(req: &PopupRequest) -> Vec<u16> {
    let text = match &req.scope {
        Some(s) => format!("{POPUP_TAG}\n{s}"),
        None => POPUP_TAG.to_string(),
    };
    text.encode_utf16().collect()
}

/// Decodes what [`encode`] made; anything else is ignored.
pub fn decode(data: &[u16]) -> Option<PopupRequest> {
    if data.len() > 8192 {
        return None;
    }
    let text = String::from_utf16(data).ok()?;
    let rest = text.strip_prefix(POPUP_TAG)?;
    if rest.is_empty() {
        return Some(PopupRequest::default());
    }
    let scope = rest.strip_prefix('\n')?;
    Some(PopupRequest {
        scope: normalize_scope(scope),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reads_the_command_line() {
        assert_eq!(from_args(&args(&["--demo"])), None);
        assert_eq!(
            from_args(&args(&["--popup"])),
            Some(PopupRequest::default())
        );
        assert_eq!(
            from_args(&args(&["--popup", "--in", r"C:\Users\Alex\Projects"])),
            Some(PopupRequest {
                scope: Some(r"C:\Users\Alex\Projects".into())
            })
        );
        // Explorer's "%V" of a drive root arrives as C:" (see normalize_scope).
        assert_eq!(
            from_args(&args(&["--popup", "--in", "D:\""])).and_then(|r| r.scope),
            Some(r"D:\".into())
        );
        // --in without a value, or a nonsense value: unscoped.
        assert_eq!(
            from_args(&args(&["--popup", "--in"])),
            Some(PopupRequest::default())
        );
        assert_eq!(
            from_args(&args(&["--popup", "--in", "::{20D04FE0}"])),
            Some(PopupRequest::default())
        );
    }

    #[test]
    fn folders_are_cleaned() {
        assert_eq!(normalize_scope(r"c:\Work\").as_deref(), Some(r"C:\Work"));
        assert_eq!(
            normalize_scope("c:/Work/Sub").as_deref(),
            Some(r"C:\Work\Sub")
        );
        assert_eq!(
            normalize_scope("\"E:\\Photos\"").as_deref(),
            Some(r"E:\Photos")
        );
        assert_eq!(normalize_scope("C:").as_deref(), Some(r"C:\"));
        assert_eq!(normalize_scope(r"C:\").as_deref(), Some(r"C:\"));
        assert_eq!(
            normalize_scope(r"\\server\share\docs\").as_deref(),
            Some(r"\\server\share\docs")
        );
        assert_eq!(normalize_scope("relative\\path"), None);
        assert_eq!(normalize_scope("C:folder"), None);
        assert_eq!(normalize_scope(""), None);
        assert_eq!(normalize_scope("\\\\"), None);
        assert_eq!(normalize_scope("C:\\a\"b"), None);
    }

    #[test]
    fn scope_terms_and_labels() {
        assert_eq!(scope_term(r"C:\Work"), r#"path:"C:\Work\""#);
        assert_eq!(scope_term(r"C:\"), r#"path:"C:\""#);
        assert_eq!(scope_term(r"\\nas\media\"), r#"path:"\\nas\media\""#);
        assert_eq!(scope_label(r"C:\Users\Alex\Projects"), "Projects");
        assert_eq!(scope_label(r"C:\"), r"C:\");
        assert_eq!(scope_label("D:"), r"D:\");
    }

    #[test]
    fn requests_survive_the_trip() {
        for req in [
            PopupRequest::default(),
            PopupRequest {
                scope: Some(r"C:\Users\Alex\مستندات".into()),
            },
        ] {
            assert_eq!(decode(&encode(&req)), Some(req));
        }
        let junk: Vec<u16> = "hello".encode_utf16().collect();
        assert_eq!(decode(&junk), None);
        assert_eq!(decode(&[0xD800]), None, "broken UTF-16");
        let tag_and_junk: Vec<u16> = "findforge-popupX".encode_utf16().collect();
        assert_eq!(decode(&tag_and_junk), None);
        assert_eq!(decode(&vec![b'a' as u16; 9000]), None, "too long");
    }
}
