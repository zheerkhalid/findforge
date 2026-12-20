//! Help while typing a query: autocomplete (`suggest`), finding the terms
//! the parser rejects (`lint`), syntax colouring (`highlight`) and pulling
//! `sort:` terms out of the text (`split_sort`).
//!
//! Everything here works on byte ranges of the original text that always
//! fall on character boundaries. The lexer mirrors `parse::tokenize`.

use super::{Now, SearchOptions};
use std::ops::Range;

/// One autocomplete suggestion: replacing `replace` (byte range of the text)
/// with `insert` completes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub replace: Range<usize>,
    pub insert: String,
    pub label: String,
    pub detail: String,
}

/// A term the parser rejects.
#[derive(Clone, Debug, PartialEq)]
pub struct BadTerm {
    pub range: Range<usize>,
    pub message: String,
}

/// The result of `lint`.
#[derive(Clone, Debug, PartialEq)]
pub struct Lint {
    pub bad: Vec<BadTerm>,
    /// The text without the bad terms; always parses.
    pub rest: String,
}

/// Syntax colouring classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    /// `size:`, colon included.
    Operator,
    /// What follows an operator.
    Value,
    /// `|`, a leading `!`, `<` and `>`.
    Logic,
    /// `"..."`, quotes included.
    Quoted,
}

const MAX_SUGGESTIONS: usize = 8;
const MAX_SORT_LEVELS: usize = 5;
const SORT_HELP: &str =
    "sort: knows name, path, size, modified, created, type and rating; add -asc or -desc.";

// --------------------------------------------------------------------------------------
// Operator tables (from parse.rs)
// --------------------------------------------------------------------------------------

/// Modifiers that may be stacked in front of a term (`case:ww:Report`).
const MODIFIERS: [&str; 13] = [
    "case:",
    "nocase:",
    "regex:",
    "path:",
    "name:",
    "ww:",
    "wholeword:",
    "diacritics:",
    "file:",
    "folder:",
    "startwith:",
    "endwith:",
    "exact:",
];

/// `name:argument` functions (and `content:`, and `sort:` which the caller
/// handles), lower case, without the colon.
const FUNCTIONS: [&str; 24] = [
    "ext",
    "size",
    "dm",
    "datemodified",
    "dc",
    "datecreated",
    "type",
    "parent",
    "infolder",
    "depth",
    "parents",
    "len",
    "rating",
    "stars",
    "rated",
    "dupe",
    "empty",
    "attrib",
    "attributes",
    "root",
    "drive",
    "volume",
    "content",
    "sort",
];

/// Operators offered while typing their name, most useful first.
const OPERATORS: &[(&str, &str)] = &[
    ("ext:", "Extensions: ext:jpg  ext:jpg;png;gif"),
    ("size:", "Size: size:>200mb  size:1mb..5mb  size:huge"),
    ("dm:", "Date modified: dm:today  dm:lastweek  dm:2026-03"),
    ("dc:", "Date created: dc:thisyear  dc:>2026-01-15"),
    ("type:", "Kind: type:folder  type:picture  type:document"),
    (
        "rating:",
        "Stars (0 to 5): rating:5  rating:>=4  rating:none",
    ),
    (
        "content:",
        "Text inside files: content:invoice  content:\"total due\"",
    ),
    ("path:", "Match the full path: path:backup"),
    ("parent:", "Directly inside a folder: parent:C:\\Projects"),
    ("folder:", "Folders only: folder:backup"),
    ("file:", "Files only: file:report"),
    ("sort:", "Sort: sort:rating-desc,size-desc  sort:name"),
    ("drive:", "Only one drive: drive:d"),
    ("depth:", "Folders deep: depth:<3  depth:2..4"),
    ("len:", "Name length: len:>100  len:5..10"),
    ("dupe:", "Names that occur more than once: dupe:"),
    ("empty:", "Folders with nothing in them: empty:"),
    ("attrib:", "Attributes h s r d l: attrib:h  attrib:rs"),
    ("rated:", "Files with any rating: rated:"),
    ("case:", "Match case for one term: case:Report"),
    ("ww:", "Whole words only: ww:port"),
    ("startwith:", "Name starts with: startwith:img"),
    ("endwith:", "Name ends with: endwith:.bak"),
    ("exact:", "The whole name: exact:readme.md"),
    ("regex:", "Regular expression: regex:^img_\\d{4}"),
    ("diacritics:", "Accents must match: diacritics:résumé"),
    ("name:", "Match the name only: name:report"),
    ("nocase:", "Ignore case for one term: nocase:Report"),
    ("wholeword:", "Whole words only: wholeword:port"),
    ("datemodified:", "Same as dm: datemodified:today"),
    ("datecreated:", "Same as dc: datecreated:thisyear"),
    ("infolder:", "Same as parent: infolder:C:\\Projects"),
    ("stars:", "Same as rating: stars:>=4"),
];

const SIZE_VALUES: &[(&str, &str)] = &[
    (">1mb", "Bigger than 1 MB"),
    (">100mb", "Bigger than 100 MB"),
    (">200mb", "Bigger than 200 MB"),
    (">1gb", "Bigger than 1 GB"),
    ("1mb..5mb", "Between 1 MB and 5 MB"),
    ("empty", "0 bytes"),
    ("tiny", "Up to 10 KB"),
    ("small", "10 KB to 100 KB"),
    ("medium", "100 KB to 1 MB"),
    ("large", "1 MB to 16 MB"),
    ("huge", "16 MB to 128 MB"),
    ("gigantic", "Over 128 MB"),
];

const SIZE_UNITS: &[(&str, &str)] = &[
    ("kb", "Kilobytes"),
    ("mb", "Megabytes"),
    ("gb", "Gigabytes"),
    ("tb", "Terabytes"),
];

const RATING_VALUES: &[(&str, &str)] = &[
    ("5", "Five stars"),
    (">=4", "Four stars or more"),
    (">=3", "Three stars or more"),
    ("1..3", "One to three stars"),
    ("none", "Files without a rating"),
];

const DATE_VALUES: &[(&str, &str)] = &[
    ("today", "Today"),
    ("yesterday", "Yesterday"),
    ("thisweek", "This week (from Monday)"),
    ("lastweek", "Last week"),
    ("thismonth", "This month"),
    ("lastmonth", "Last month"),
    ("thisyear", "This year"),
    ("lastyear", "Last year"),
    ("last7days", "The last 7 days, up to now"),
    ("last30days", "The last 30 days, up to now"),
];

const TYPE_VALUES: &[(&str, &str)] = &[
    ("folder", "Folders only"),
    ("file", "Files only"),
    ("picture", "Pictures"),
    ("video", "Videos"),
    ("audio", "Audio"),
    ("document", "Documents"),
    ("compressed", "Archives"),
    ("executable", "Programs"),
];

const COMMON_EXTS: [&str; 10] = [
    "jpg", "png", "pdf", "docx", "xlsx", "mp4", "mp3", "zip", "txt", "exe",
];

/// Sort fields: (id, default ascending, label).
const SORT_FIELDS: [(&str, bool, &str); 7] = [
    ("name", true, "Name"),
    ("path", true, "Path"),
    ("size", false, "Size"),
    ("modified", false, "Date modified"),
    ("created", false, "Date created"),
    ("type", true, "Type"),
    ("rating", false, "Rating"),
];

// --------------------------------------------------------------------------------------
// Lexer
// --------------------------------------------------------------------------------------

enum Ev {
    /// A term, quotes included (an unclosed quote runs to the end).
    Term(Range<usize>),
    /// `|`, `!`, `<` or `>` at this byte.
    Logic(usize),
    /// Whitespace outside quotes, at this group depth.
    Space(usize),
}

/// Walks `text` with the same rules as `parse::tokenize`.
fn lex(text: &str, mut f: impl FnMut(Ev)) {
    let mut in_quote = false;
    let mut depth = 0usize;
    let mut cur: Option<usize> = None;
    let mut end = 0usize;
    let mut last: Option<char> = None;
    let flush =
        |cur: &mut Option<usize>, last: &mut Option<char>, end: usize, f: &mut dyn FnMut(Ev)| {
            if let Some(start) = cur.take() {
                f(Ev::Term(start..end));
            }
            *last = None;
        };
    for (i, c) in text.char_indices() {
        let next = i + c.len_utf8();
        if in_quote {
            if c == '"' {
                in_quote = false;
            } else {
                last = Some(c);
            }
            end = next;
            continue;
        }
        match c {
            '"' => {
                cur.get_or_insert(i);
                in_quote = true;
                end = next;
            }
            c if c.is_whitespace() => {
                flush(&mut cur, &mut last, end, &mut f);
                f(Ev::Space(depth));
            }
            '|' => {
                flush(&mut cur, &mut last, end, &mut f);
                f(Ev::Logic(i));
            }
            '!' if cur.is_none() => f(Ev::Logic(i)),
            '<' if cur.is_none() => {
                depth += 1;
                f(Ev::Logic(i));
            }
            '>' if depth > 0 && !matches!(last, Some(':' | '<' | '>' | '=')) => {
                flush(&mut cur, &mut last, end, &mut f);
                depth -= 1;
                f(Ev::Logic(i));
            }
            _ => {
                cur.get_or_insert(i);
                last = Some(c);
                end = next;
            }
        }
    }
    flush(&mut cur, &mut last, end, &mut f);
}

/// Top-level terms: split at whitespace outside quotes and outside groups.
fn top_terms(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut cur: Option<Range<usize>> = None;
    lex(text, |ev| {
        let r = match ev {
            Ev::Term(r) => r,
            Ev::Logic(i) => i..i + 1,
            Ev::Space(depth) => {
                if depth == 0 {
                    out.extend(cur.take());
                }
                return;
            }
        };
        match &mut cur {
            Some(c) => c.end = r.end,
            None => cur = Some(r),
        }
    });
    out.extend(cur);
    out
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn is_function(name: &str) -> bool {
    FUNCTIONS.iter().any(|f| f.eq_ignore_ascii_case(name))
}

/// The length of a modifier at the start of `s`, if there is one.
fn modifier_len(s: &str) -> Option<usize> {
    MODIFIERS
        .iter()
        .find(|m| starts_with_ci(s, m))
        .map(|m| m.len())
}

fn is_sort_term(term: &str) -> bool {
    starts_with_ci(term, "sort:")
}

fn floor_boundary(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

// --------------------------------------------------------------------------------------
// suggest
// --------------------------------------------------------------------------------------

/// Suggestions for the word under the caret (`cursor` = byte offset in
/// `text`), best first, at most 8. `label` is the completed piece as it reads
/// (`size:`, `>200mb`, `png`, `size-desc`), `detail` a short explanation.
pub fn suggest(text: &str, cursor: usize, recent_exts: &[String]) -> Vec<Suggestion> {
    let cursor = floor_boundary(text, cursor);
    let mut term: Option<Range<usize>> = None;
    lex(text, |ev| {
        if let Ev::Term(r) = ev {
            if term.is_none() && r.start <= cursor && cursor <= r.end {
                term = Some(r);
            }
        }
    });
    let Some(term) = term else {
        return Vec::new();
    };
    let typed_all = &text[term.start..cursor];
    if typed_all.contains('"') {
        return Vec::new(); // inside (or after) a quote
    }
    // Skip stacked modifiers that are fully typed.
    let mut start = term.start;
    while let Some(n) = modifier_len(&text[start..cursor]) {
        if starts_with_ci(&text[start..], "regex:") {
            return Vec::new(); // the rest is a regular expression
        }
        start += n;
    }
    let typed = &text[start..cursor];
    let word = &text[start..term.end];
    let mut out = Vec::new();
    match typed.find(':') {
        None => {
            if word.contains(':') || !typed.starts_with(|c: char| c.is_ascii_alphabetic()) {
                return out;
            }
            for (name, detail) in OPERATORS {
                if out.len() == MAX_SUGGESTIONS {
                    break;
                }
                if starts_with_ci(name, typed) {
                    out.push(Suggestion {
                        replace: start..term.end,
                        insert: (*name).to_string(),
                        label: (*name).to_string(),
                        detail: (*detail).to_string(),
                    });
                }
            }
        }
        Some(colon) => {
            let op = &typed[..colon];
            let vstart = start + colon + 1;
            let value = &text[vstart..cursor];
            let vend = term.end;
            let lower = op.to_ascii_lowercase();
            match lower.as_str() {
                "size" => size_values(value, vstart..vend, &mut out),
                "rating" | "stars" => {
                    fixed_values(RATING_VALUES, "", value, vstart..vend, &mut out)
                }
                "dm" | "dc" | "datemodified" | "datecreated" => {
                    let cmp = value.len() - value.trim_start_matches(['<', '>', '=']).len();
                    let (c, v) = value.split_at(cmp);
                    fixed_values(DATE_VALUES, c, v, vstart..vend, &mut out)
                }
                "type" => fixed_values(TYPE_VALUES, "", value, vstart..vend, &mut out),
                "ext" => ext_values(text, value, vstart, cursor, vend, recent_exts, &mut out),
                "sort" => sort_values(text, value, vstart, cursor, vend, &mut out),
                _ => {}
            }
        }
    }
    out.truncate(MAX_SUGGESTIONS);
    out
}

fn push_value(out: &mut Vec<Suggestion>, replace: Range<usize>, insert: String, detail: &str) {
    if out.len() < MAX_SUGGESTIONS && !out.iter().any(|s| s.insert == insert) {
        out.push(Suggestion {
            replace,
            label: insert.clone(),
            insert,
            detail: detail.to_string(),
        });
    }
}

/// Values from a table that start with `typed` (and are not exactly it),
/// each with `prefix` (a comparison sign) in front.
fn fixed_values(
    table: &[(&str, &str)],
    prefix: &str,
    typed: &str,
    replace: Range<usize>,
    out: &mut Vec<Suggestion>,
) {
    for (v, detail) in table {
        if starts_with_ci(v, typed) && v.len() > typed.len() {
            push_value(out, replace.clone(), format!("{prefix}{v}"), detail);
        }
    }
}

fn size_values(typed: &str, replace: Range<usize>, out: &mut Vec<Suggestion>) {
    // Units after a number: `>200` -> `>200mb`; also after `1mb..5`.
    let last = typed.rfind("..").map(|i| i + 2).unwrap_or(0);
    let tail = &typed[last..];
    let num_start = tail.len() - tail.trim_start_matches(['<', '>', '=']).len();
    let digits = tail[num_start..]
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(tail.len() - num_start);
    if digits > 0 {
        let unit_at = last + num_start + digits;
        let (head, unit) = typed.split_at(unit_at);
        for (u, detail) in SIZE_UNITS {
            if starts_with_ci(u, unit) && u.len() > unit.len() {
                push_value(out, replace.clone(), format!("{head}{u}"), detail);
            }
        }
    }
    fixed_values(SIZE_VALUES, "", typed, replace, out);
}

/// Completes the last item of an `ext:` list (`ext:jpg;p` -> `png`).
fn ext_values(
    text: &str,
    value: &str,
    vstart: usize,
    cursor: usize,
    vend: usize,
    recent: &[String],
    out: &mut Vec<Suggestion>,
) {
    let item_at = value.rfind([';', ',']).map(|i| i + 1).unwrap_or(0);
    let item = &value[item_at..];
    let item = item.trim_start_matches("*.").trim_start_matches('.');
    let istart = vstart + (value.len() - item.len());
    let iend = text[cursor..vend]
        .find([';', ','])
        .map(|i| cursor + i)
        .unwrap_or(vend);
    let listed = &text[vstart..vend];
    let already = |e: &str| {
        listed.split([';', ',']).any(|x| {
            x.trim_start_matches("*.")
                .trim_start_matches('.')
                .eq_ignore_ascii_case(e)
        })
    };
    let recent = recent
        .iter()
        .map(|e| (e.trim_start_matches('.'), "Recently used"));
    let common = COMMON_EXTS.iter().map(|e| (*e, "Extension"));
    for (e, detail) in recent.chain(common) {
        if out.len() == MAX_SUGGESTIONS {
            break;
        }
        if e.is_empty() || e.len() <= item.len() || !starts_with_ci(e, item) || already(e) {
            continue;
        }
        let e = e.to_lowercase();
        push_value(out, istart..iend, e, detail);
    }
}

/// Completes the last level of a `sort:` list (`sort:size-desc,` -> `name-asc`...).
fn sort_values(
    text: &str,
    value: &str,
    vstart: usize,
    cursor: usize,
    vend: usize,
    out: &mut Vec<Suggestion>,
) {
    let item_at = value.rfind(',').map(|i| i + 1).unwrap_or(0);
    let item = &value[item_at..];
    let istart = vstart + item_at;
    let iend = text[cursor..vend]
        .find(',')
        .map(|i| cursor + i)
        .unwrap_or(vend);
    let used: Vec<&str> = value[..item_at]
        .split(',')
        .filter_map(|l| sort_level(l).ok().flatten().map(|(f, _)| f))
        .collect();
    // Default directions first, then the other ones.
    for pass_default in [true, false] {
        for (id, asc_default, label) in SORT_FIELDS {
            if used.contains(&id) {
                continue;
            }
            let asc = if pass_default {
                asc_default
            } else {
                !asc_default
            };
            let dir = if asc { "asc" } else { "desc" };
            let v = format!("{id}-{dir}");
            if starts_with_ci(&v, item) && v.len() > item.len() {
                let detail = format!("{label}, {}", if asc { "ascending" } else { "descending" });
                push_value(out, istart..iend, v, &detail);
            }
        }
    }
}

// --------------------------------------------------------------------------------------
// lint
// --------------------------------------------------------------------------------------

/// Splits the text into terms and finds the ones the parser rejects. See
/// `Lint`. `sort:` terms are checked with `split_sort`, not the parser.
pub fn lint(text: &str, options: &SearchOptions, now: Now) -> Lint {
    let parses = |t: &str| super::parse(t, None, options, now);
    let sorts_ok = || !contains_ci(text, "sort:") || split_sort(text).is_ok();
    let whole = parses(text);
    if whole.is_ok() && sorts_ok() {
        return Lint {
            bad: Vec::new(),
            rest: text.to_string(),
        };
    }
    if options.regex || text.len() > 16 * 1024 {
        // One expression: all or nothing.
        let t = text.trim_start();
        let start = text.len() - t.len();
        let message = match whole {
            Err(m) => m,
            Ok(_) => {
                return Lint {
                    bad: Vec::new(),
                    rest: text.to_string(),
                }
            }
        };
        return Lint {
            bad: vec![BadTerm {
                range: start..start + t.trim_end().len(),
                message,
            }],
            rest: String::new(),
        };
    }
    let terms = top_terms(text);
    let mut keep = vec![true; terms.len()];
    let mut bad = Vec::new();
    for (i, r) in terms.iter().enumerate() {
        let t = &text[r.clone()];
        let res = if is_sort_term(t) {
            split_sort(t).map(|_| ()).map_err(|(_, m)| m)
        } else {
            parses(t).map(|_| ())
        };
        if let Err(message) = res {
            keep[i] = false;
            bad.push(BadTerm {
                range: r.clone(),
                message,
            });
        }
    }
    let mut rest = join_kept(text, &terms, &keep);
    // Terms that are fine alone may still clash (`content:x | y`): drop
    // terms from the end until the rest parses.
    while let Err(message) = parses(&rest) {
        let Some(i) = keep.iter().rposition(|k| *k) else {
            rest.clear();
            break;
        };
        keep[i] = false;
        bad.push(BadTerm {
            range: terms[i].clone(),
            message,
        });
        rest = join_kept(text, &terms, &keep);
    }
    bad.sort_by_key(|b| b.range.start);
    Lint { bad, rest }
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// The kept terms, each with the whitespace that was in front of it (none
/// for the first one kept), plus the text's leading and trailing whitespace
/// when the first / last term is kept.
fn join_kept(text: &str, terms: &[Range<usize>], keep: &[bool]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut first = true;
    for (i, r) in terms.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        let gap_start = if i == 0 { 0 } else { terms[i - 1].end };
        if !first || i == 0 {
            out.push_str(&text[gap_start..r.start]);
        }
        out.push_str(&text[r.clone()]);
        first = false;
    }
    if let (Some(last), Some(true)) = (terms.last(), keep.last()) {
        out.push_str(&text[last.end..]);
    } else if terms.is_empty() {
        out.push_str(text);
    }
    out
}

// --------------------------------------------------------------------------------------
// highlight
// --------------------------------------------------------------------------------------

/// Syntax colouring: byte ranges of recognised pieces, ascending and not
/// overlapping. Plain words are not listed.
pub fn highlight(text: &str) -> Vec<(Range<usize>, Tok)> {
    let mut out = Vec::new();
    lex(text, |ev| match ev {
        Ev::Logic(i) => out.push((i..i + 1, Tok::Logic)),
        Ev::Space(_) => {}
        Ev::Term(r) => term_pieces(text, r, &mut out),
    });
    out
}

fn term_pieces(text: &str, r: Range<usize>, out: &mut Vec<(Range<usize>, Tok)>) {
    let s = &text[r.clone()];
    let mut p = 0;
    if !s.starts_with('"') {
        while let Some(n) = modifier_len(&s[p..]) {
            let regex = starts_with_ci(&s[p..], "regex:");
            out.push((r.start + p..r.start + p + n, Tok::Operator));
            p += n;
            if regex {
                pieces(text, r.start + p..r.end, Some(Tok::Value), out);
                return;
            }
        }
        if let Some(colon) = s[p..].find(':') {
            if is_function(&s[p..p + colon]) {
                let op_end = r.start + p + colon + 1;
                out.push((r.start + p..op_end, Tok::Operator));
                pieces(text, op_end..r.end, Some(Tok::Value), out);
                return;
            }
        }
    }
    pieces(text, r.start + p..r.end, PLAIN, out);
}

/// Marker for "not coloured" in `pieces`.
const PLAIN: Option<Tok> = None;

/// Splits `r` into quoted parts and the rest (coloured `other`, or not at all).
fn pieces(text: &str, r: Range<usize>, other: Option<Tok>, out: &mut Vec<(Range<usize>, Tok)>) {
    let s = &text[r.clone()];
    let mut at = 0;
    while at < s.len() {
        let (len, tok) = match s[at..].strip_prefix('"') {
            Some(after) => (
                after.find('"').map(|i| i + 2).unwrap_or(s.len() - at),
                Some(Tok::Quoted),
            ),
            None => (s[at..].find('"').unwrap_or(s.len() - at), other),
        };
        if let Some(tok) = tok {
            out.push((r.start + at..r.start + at + len, tok));
        }
        at += len;
    }
}

// --------------------------------------------------------------------------------------
// split_sort
// --------------------------------------------------------------------------------------

/// One `sort:` level: `Ok(None)` for an empty item.
fn sort_level(item: &str) -> Result<Option<(&'static str, bool)>, ()> {
    let item = item.trim();
    if item.is_empty() {
        return Ok(None);
    }
    let (field, dir) = match item.split_once('-') {
        Some((f, d)) => (f, Some(d)),
        None => (item, None),
    };
    let field = field.to_ascii_lowercase();
    let (id, asc_default) = match field.as_str() {
        "name" => ("name", true),
        "path" => ("path", true),
        "size" => ("size", false),
        "modified" | "dm" | "date" => ("modified", false),
        "created" | "dc" => ("created", false),
        "type" | "ext" => ("type", true),
        "rating" | "stars" => ("rating", false),
        _ => return Err(()),
    };
    let asc = match dir.map(|d| d.to_ascii_lowercase()) {
        None => asc_default,
        Some(d) => match d.as_str() {
            "asc" | "ascending" => true,
            "desc" | "descending" => false,
            _ => return Err(()),
        },
    };
    Ok(Some((id, asc)))
}

/// Sort levels: (field id, ascending).
pub type SortLevels = Vec<(String, bool)>;

/// Pulls `sort:` terms out of the text. Returns the text without them
/// (trimmed, a single space where one was removed; unchanged when there is
/// none) and the levels, if any. See the module docs of the caller.
pub fn split_sort(text: &str) -> Result<(String, Option<SortLevels>), (Range<usize>, String)> {
    if !contains_ci(text, "sort:") {
        return Ok((text.to_string(), None));
    }
    let mut levels: SortLevels = Vec::new();
    let mut removed: Vec<Range<usize>> = Vec::new();
    for r in top_terms(text) {
        let t = &text[r.clone()];
        let Some(value) = strip_prefix_ci(t, "sort:") else {
            continue;
        };
        for item in value.split(',') {
            match sort_level(item) {
                Ok(Some((id, asc))) => {
                    if levels.len() < MAX_SORT_LEVELS && !levels.iter().any(|(f, _)| f == id) {
                        levels.push((id.to_string(), asc));
                    }
                }
                Ok(None) => {}
                Err(()) => return Err((r, SORT_HELP.to_string())),
            }
        }
        removed.push(r);
    }
    if removed.is_empty() {
        return Ok((text.to_string(), None));
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in &removed {
        let piece = text[at..r.start].trim_end();
        let piece = if out.is_empty() {
            piece.trim_start()
        } else {
            piece
        };
        if !piece.is_empty() {
            out.push_str(piece);
        }
        at = r.end;
        // Collapse the whitespace after the removed term into one space.
        let after = text[at..].trim_start();
        at = text.len() - after.len();
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.push_str(text[at..].trim_end());
    let out = out.trim().to_string();
    Ok((out, (!levels.is_empty()).then_some(levels)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Now = Now {
        unix: 1_773_837_000,
        utc_offset_secs: 3 * 3600,
    };

    fn opts() -> SearchOptions {
        SearchOptions::default()
    }

    fn inserts(text: &str) -> Vec<String> {
        suggest(text, text.len(), &[])
            .into_iter()
            .map(|s| s.insert)
            .collect()
    }

    fn apply(text: &str, s: &Suggestion) -> String {
        format!(
            "{}{}{}",
            &text[..s.replace.start],
            s.insert,
            &text[s.replace.end..]
        )
    }

    fn check_boundaries(text: &str, r: &Range<usize>) {
        assert!(r.start <= r.end && r.end <= text.len(), "{r:?}");
        assert!(
            text.is_char_boundary(r.start) && text.is_char_boundary(r.end),
            "{r:?}"
        );
    }

    #[test]
    fn operator_names() {
        let s = suggest("si", 2, &[]);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].insert, "size:");
        assert_eq!(s[0].replace, 0..2);
        assert!(s[0].detail.contains("size:>200mb"));
        let e = inserts("e");
        assert_eq!(e[0], "ext:");
        assert!(e.contains(&"empty:".to_string()) && e.contains(&"exact:".to_string()));
        assert!(e.contains(&"endwith:".to_string()));
        assert_eq!(inserts("SI"), vec!["size:"]);
        assert_eq!(inserts("so"), vec!["sort:"]);
        assert!(inserts("d").len() <= MAX_SUGGESTIONS);
        // NOT and groups stay outside the replaced range.
        let s = suggest("!si", 3, &[]);
        assert_eq!(s[0].replace, 1..3);
        assert_eq!(apply("!si", &s[0]), "!size:");
        let s = suggest("<si", 3, &[]);
        assert_eq!(apply("<si", &s[0]), "<size:");
        let s = suggest("a <b|si>", 7, &[]);
        assert_eq!(apply("a <b|si>", &s[0]), "a <b|size:>");
        // After modifiers.
        assert_eq!(
            apply("file:si", &suggest("file:si", 7, &[])[0]),
            "file:size:"
        );
        // Middle of the text.
        let t = "report si dm:today";
        let s = suggest(t, 9, &[]);
        assert_eq!(apply(t, &s[0]), "report size: dm:today");
    }

    #[test]
    fn no_suggestions() {
        assert!(inserts("").is_empty());
        assert!(inserts("report ").is_empty());
        assert!(inserts("report").is_empty());
        assert!(inserts("holiday").is_empty());
        assert!(inserts("\"si").is_empty());
        assert!(inserts("\"a si").is_empty());
        assert!(inserts("path:\"C:\\si").is_empty());
        assert!(inserts("123").is_empty());
        assert!(inserts("size:>1mb").is_empty());
        assert!(inserts("dm:today").is_empty());
        assert!(inserts("dupe:").is_empty());
        assert!(inserts("regex:si").is_empty());
        assert!(inserts("parent:C:\\x").is_empty());
        // Caret inside a word that already has a value.
        assert!(suggest("size:>1mb", 2, &[]).is_empty());
    }

    #[test]
    fn values() {
        let s = inserts("size:");
        assert_eq!(&s[..5], [">1mb", ">100mb", ">200mb", ">1gb", "1mb..5mb"]);
        assert_eq!(s.len(), MAX_SUGGESTIONS);
        let r = suggest("size:", 5, &[]);
        assert_eq!(r[0].replace, 5..5);
        assert_eq!(apply("size:", &r[0]), "size:>1mb");
        assert_eq!(
            inserts("size:>200"),
            vec![">200kb", ">200mb", ">200gb", ">200tb"]
        );
        assert_eq!(inserts("size:>200m"), vec![">200mb"]);
        assert_eq!(
            inserts("size:1mb..5"),
            vec!["1mb..5kb", "1mb..5mb", "1mb..5gb", "1mb..5tb"]
        );
        assert_eq!(inserts("size:h"), vec!["huge"]);
        assert_eq!(inserts("size:>1")[..4], [">1kb", ">1mb", ">1gb", ">1tb"]);
        assert_eq!(inserts("rating:"), vec!["5", ">=4", ">=3", "1..3", "none"]);
        assert_eq!(inserts("rating:>"), vec![">=4", ">=3"]);
        assert_eq!(inserts("dm:to"), vec!["today"]);
        assert_eq!(
            inserts("dc:last"),
            vec![
                "lastweek",
                "lastmonth",
                "lastyear",
                "last7days",
                "last30days"
            ]
        );
        assert_eq!(
            inserts("dm:>this"),
            vec![">thisweek", ">thismonth", ">thisyear"]
        );
        assert_eq!(inserts("type:p"), vec!["picture"]);
        assert_eq!(inserts("Type:F"), vec!["folder", "file"]);
        // Every value suggestion parses.
        for op in ["size:", "rating:", "dm:", "dc:", "type:"] {
            for v in inserts(op) {
                let q = format!("{op}{v}");
                assert!(super::super::parse(&q, None, &opts(), NOW).is_ok(), "{q}");
            }
        }
    }

    #[test]
    fn ext_values() {
        assert_eq!(inserts("ext:jp"), vec!["jpg"]);
        let s = suggest("ext:jpg;p", 9, &[]);
        assert_eq!(
            s.iter().map(|s| s.insert.as_str()).collect::<Vec<_>>(),
            ["png", "pdf"]
        );
        assert_eq!(s[0].replace, 8..9);
        assert_eq!(apply("ext:jpg;p", &s[0]), "ext:jpg;png");
        // Already listed ones are not offered again.
        assert!(!inserts("ext:png;").contains(&"png".to_string()));
        let recent = vec!["psd".to_string(), ".PDF".to_string(), "rs".to_string()];
        let s: Vec<String> = suggest("ext:p", 5, &recent)
            .into_iter()
            .map(|s| s.insert)
            .collect();
        assert_eq!(s, ["psd", "pdf", "png"]);
        let s: Vec<String> = suggest("ext:", 4, &recent)
            .into_iter()
            .map(|s| s.insert)
            .collect();
        assert_eq!(&s[..4], ["psd", "pdf", "rs", "jpg"]);
        assert_eq!(s.len(), MAX_SUGGESTIONS);
        // Caret in the middle of a list replaces only that item.
        let t = "ext:jpg;p;gif";
        let s = suggest(t, 9, &[]);
        assert_eq!(apply(t, &s[0]), "ext:jpg;png;gif");
    }

    #[test]
    fn sort_suggestions() {
        assert_eq!(inserts("sort:ra"), vec!["rating-desc", "rating-asc"]);
        assert_eq!(inserts("sort:size-"), vec!["size-desc", "size-asc"]);
        assert_eq!(inserts("sort:size-d"), vec!["size-desc"]);
        let s = suggest("sort:size-desc,", 15, &[]);
        assert_eq!(s[0].replace, 15..15);
        let v: Vec<&str> = s.iter().map(|s| s.insert.as_str()).collect();
        assert!(!v.iter().any(|x| x.starts_with("size")));
        assert_eq!(&v[..3], ["name-asc", "path-asc", "modified-desc"]);
        assert_eq!(apply("sort:size-desc,", &s[0]), "sort:size-desc,name-asc");
        let v = inserts("sort:");
        assert_eq!(
            &v[..7],
            [
                "name-asc",
                "path-asc",
                "size-desc",
                "modified-desc",
                "created-desc",
                "type-asc",
                "rating-desc"
            ]
        );
        // Every suggestion is a valid sort.
        for v in inserts("sort:size-desc,") {
            assert!(split_sort(&format!("sort:size-desc,{v}")).is_ok(), "{v}");
        }
    }

    #[test]
    fn rtl_and_accents() {
        for t in [
            "ڕاپۆرت si",
            "ڕاپۆرت size:>1",
            "résumé ext:p",
            "ڕاپۆرت",
            "\"ڕاپۆ si",
        ] {
            for c in 0..=t.len() + 2 {
                for s in suggest(t, c, &[]) {
                    check_boundaries(t, &s.replace);
                }
            }
        }
        let t = "ڕاپۆرت si";
        let s = suggest(t, t.len(), &[]);
        assert_eq!(apply(t, &s[0]), "ڕاپۆرت size:");
        assert!(suggest("ڕاپۆرت", "ڕاپۆرت".len(), &[]).is_empty());
    }

    #[test]
    fn lint_terms() {
        let l = lint("report size:abc", &opts(), NOW);
        assert_eq!(l.bad.len(), 1);
        assert_eq!(l.bad[0].range, 7..15);
        assert!(l.bad[0].message.starts_with("size:"));
        assert_eq!(l.rest, "report");

        let l = lint("rating:9 holiday", &opts(), NOW);
        assert_eq!(l.bad[0].range, 0..8);
        assert!(l.bad[0].message.contains("rating:"));
        assert_eq!(l.rest, "holiday");

        // The parser accepts an unclosed quote.
        let l = lint("x \"annual", &opts(), NOW);
        assert!(l.bad.is_empty());
        assert_eq!(l.rest, "x \"annual");
        let l = lint("\"annual report size:zz", &opts(), NOW);
        assert!(l.bad.is_empty(), "the quote runs to the end");

        let l = lint("photo <a|b", &opts(), NOW);
        assert_eq!(l.bad.len(), 1);
        assert_eq!(l.bad[0].range, 6..10);
        assert!(l.bad[0].message.contains('<'));
        assert_eq!(l.rest, "photo");
        // An unclosed group with spaces is one term.
        let l = lint("photo <a b", &opts(), NOW);
        assert_eq!(l.bad[0].range, 6..10);

        let l = lint("regex:( pic", &opts(), NOW);
        assert_eq!(l.bad[0].range, 0..7);
        assert!(l.bad[0].message.contains("regular expression"));
        assert_eq!(l.rest, "pic");

        let t = "  report  ext:jpg|png <a b> !draft dm:today sort:size-desc ";
        let l = lint(t, &opts(), NOW);
        assert!(l.bad.is_empty());
        assert_eq!(l.rest, t);

        let l = lint("size:x rating:9 dm:soon", &opts(), NOW);
        assert_eq!(l.bad.len(), 3);
        assert_eq!(l.rest, "");
        assert!(super::super::parse(&l.rest, None, &opts(), NOW).is_ok());

        // Spaces: bad terms in the middle and at the end.
        assert_eq!(lint("a size:x  b", &opts(), NOW).rest, "a  b");
        assert_eq!(lint("a  b size:x", &opts(), NOW).rest, "a  b");
        assert_eq!(lint("size:x a", &opts(), NOW).rest, "a");

        // A bad sort term is reported by split_sort.
        let l = lint("a sort:bogus", &opts(), NOW);
        assert_eq!(l.bad.len(), 1);
        assert_eq!(l.bad[0].range, 2..12);
        assert!(l.bad[0].message.contains("sort:"));
        assert_eq!(l.rest, "a");

        // Terms fine alone but not together: the rest still parses.
        let l = lint("content:x | y", &opts(), NOW);
        assert!(!l.bad.is_empty());
        assert!(super::super::parse(&l.rest, None, &opts(), NOW).is_ok());

        // Regex mode: the whole text is one expression.
        let re = SearchOptions {
            regex: true,
            ..opts()
        };
        let l = lint(" a( ", &re, NOW);
        assert_eq!(l.bad[0].range, 1..3);
        assert_eq!(l.rest, "");
    }

    #[test]
    fn lint_rtl() {
        let t = "ڕاپۆرت size:abc résumé rating:9";
        let l = lint(t, &opts(), NOW);
        assert_eq!(l.bad.len(), 2);
        for b in &l.bad {
            check_boundaries(t, &b.range);
        }
        assert_eq!(&t[l.bad[0].range.clone()], "size:abc");
        assert_eq!(&t[l.bad[1].range.clone()], "rating:9");
        assert_eq!(l.rest, "ڕاپۆرت résumé");
        let t = "ڕاپۆرت size:>1mb";
        assert_eq!(lint(t, &opts(), NOW).rest, t);
    }

    #[test]
    fn highlighting() {
        let t = "size:>1mb !draft \"a b\" ext:jpg|png";
        assert_eq!(
            highlight(t),
            vec![
                (0..5, Tok::Operator),
                (5..9, Tok::Value),
                (10..11, Tok::Logic),
                (17..22, Tok::Quoted),
                (23..27, Tok::Operator),
                (27..30, Tok::Value),
                (30..31, Tok::Logic),
            ]
        );
        assert_eq!(
            highlight("<a|b> case:x path:\"C:\\My Docs\" foo:bar"),
            vec![
                (0..1, Tok::Logic),
                (2..3, Tok::Logic),
                (4..5, Tok::Logic),
                (6..11, Tok::Operator),
                (13..18, Tok::Operator),
                (18..30, Tok::Quoted),
            ]
        );
        assert_eq!(
            highlight("<size:>1mb>"),
            vec![
                (0..1, Tok::Logic),
                (1..6, Tok::Operator),
                (6..10, Tok::Value),
                (10..11, Tok::Logic),
            ]
        );
        assert_eq!(
            highlight("regex:a|b"),
            vec![
                (0..6, Tok::Operator),
                (6..7, Tok::Value),
                (7..8, Tok::Logic)
            ]
        );
        assert!(highlight("report wow!.txt").is_empty());
        let t = "ڕاپۆرت size:>1mb \"ڕاپۆ";
        let h = highlight(t);
        for (r, _) in &h {
            check_boundaries(t, r);
        }
        assert_eq!(h.len(), 3);
        assert_eq!(&t[h[2].0.clone()], "\"ڕاپۆ");
        for w in h.windows(2) {
            assert!(w[0].0.end <= w[1].0.start);
        }
    }

    fn levels(v: &[(&str, bool)]) -> Option<SortLevels> {
        Some(v.iter().map(|(f, a)| (f.to_string(), *a)).collect())
    }

    #[test]
    fn sorting() {
        assert_eq!(
            split_sort("report sort:rating-desc,size-desc ext:jpg").unwrap(),
            (
                "report ext:jpg".to_string(),
                levels(&[("rating", false), ("size", false)])
            )
        );
        assert_eq!(
            split_sort("sort:size").unwrap(),
            (String::new(), levels(&[("size", false)]))
        );
        assert_eq!(
            split_sort("a sort:name sort:DM-asc,stars,ext  b").unwrap(),
            (
                "a b".to_string(),
                levels(&[
                    ("name", true),
                    ("modified", true),
                    ("rating", false),
                    ("type", true)
                ])
            )
        );
        // Dedupe: first wins; at most five.
        assert_eq!(
            split_sort("sort:size-asc,size-desc,date sort:dc")
                .unwrap()
                .1,
            levels(&[("size", true), ("modified", false), ("created", false)])
        );
        assert_eq!(
            split_sort("sort:name,path,size,dm,dc,type,rating")
                .unwrap()
                .1
                .unwrap()
                .len(),
            5
        );
        // Quotes are not sort terms.
        assert_eq!(
            split_sort("\"sort:size\" x").unwrap(),
            ("\"sort:size\" x".to_string(), None)
        );
        assert_eq!(
            split_sort("plain  text").unwrap(),
            ("plain  text".to_string(), None)
        );
        // Errors.
        let (r, m) = split_sort("a sort:colour").unwrap_err();
        assert_eq!(r, 2..13);
        assert!(m.contains("-asc or -desc"));
        assert_eq!(split_sort("sort:size-up").unwrap_err().0, 0..12);
        assert_eq!(split_sort("x sort:name,bad y").unwrap_err().0, 2..15);
        // Unicode around.
        assert_eq!(
            split_sort("ڕاپۆرت sort:size résumé").unwrap().0,
            "ڕاپۆرت résumé"
        );
    }
}
