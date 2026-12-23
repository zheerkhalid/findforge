//! The size limit of the filter bar ("hide files under 200 MB"): picked
//! with a few clicks instead of typing `size:`. It becomes one more filter
//! query, ANDed with the typed search and the active filter, so it runs on
//! the sizes kept in the index (no disk access) like any other term.

use serde::{Deserialize, Serialize};

pub const KB: u64 = 1 << 10;
pub const MB: u64 = 1 << 20;
pub const GB: u64 = 1 << 30;
pub const TB: u64 = 1 << 40;

/// Units offered next to the number boxes.
pub const UNITS: [(&str, u64); 4] = [("KB", KB), ("MB", MB), ("GB", GB), ("TB", TB)];

/// The quick picks: a minimum size each.
pub const QUICK_PICKS: [u64; 4] = [MB, 100 * MB, 200 * MB, GB];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SizeLimit {
    /// Smallest size shown, in bytes (`None`: any).
    pub min: Option<u64>,
    /// Largest size shown, in bytes (`None`: any).
    pub max: Option<u64>,
    /// The limit hides folders too (folders have no size of their own, so
    /// they are hidden by any minimum). Off: folders are always shown.
    pub folders_too: bool,
}

impl SizeLimit {
    pub fn is_active(&self) -> bool {
        self.min.is_some() || self.max.is_some()
    }

    /// The limit as query text for the parser, or `None` when inactive.
    pub fn to_query(&self) -> Option<String> {
        let mut terms = Vec::new();
        match (self.min, self.max) {
            (None, None) => return None,
            (Some(a), Some(b)) => {
                let (a, b) = (a.min(b), a.max(b));
                terms.push(format!("size:{a}..{b}"));
            }
            (Some(a), None) => terms.push(format!("size:>={a}")),
            (None, Some(b)) => terms.push(format!("size:<={b}")),
        }
        let sizes = terms.join(" ");
        Some(if self.folders_too {
            format!("type:file {sizes}")
        } else {
            format!("<type:folder | <{sizes}>>")
        })
    }

    /// The text of the chip: `≥ 200 MB`, `≤ 1 GB`, `10 MB – 1 GB`.
    pub fn label(&self) -> String {
        match (self.min, self.max) {
            (Some(a), Some(b)) => format!("{} – {}", fmt_amount(a.min(b)), fmt_amount(a.max(b))),
            (Some(a), None) => format!("≥ {}", fmt_amount(a)),
            (None, Some(b)) => format!("≤ {}", fmt_amount(b)),
            (None, None) => "Any size".into(),
        }
    }
}

/// Bytes as the shortest exact amount of one unit: `200 MB`, `1.5 GB`, `700 B`.
pub fn fmt_amount(bytes: u64) -> String {
    for (name, mult) in UNITS.iter().rev() {
        if bytes >= *mult {
            let v = bytes as f64 / *mult as f64;
            let text = if (v - v.round()).abs() < 1e-9 {
                format!("{}", v.round() as u64)
            } else {
                let t = format!("{v:.2}");
                t.trim_end_matches('0').trim_end_matches('.').to_string()
            };
            return format!("{text} {name}");
        }
    }
    format!("{bytes} B")
}

/// The unit that `bytes` is best shown in, and the number in it (for the
/// edit boxes).
pub fn split_amount(bytes: u64) -> (String, usize) {
    let shown = fmt_amount(bytes);
    let (num, unit) = shown.split_once(' ').unwrap_or((&shown, "B"));
    let unit_index = UNITS.iter().position(|(n, _)| *n == unit).unwrap_or(0);
    let num = if unit == "B" {
        // Below one KB: show it in KB.
        let v = bytes as f64 / KB as f64;
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        num.to_string()
    };
    (num, unit_index)
}

/// What the user typed in a number box with the unit picked next to it:
/// `None` for an empty box ("any"), `Err` for something that is no size.
/// The box may also hold a unit of its own (`1.5 gb`, `700kb`).
pub fn parse_input(text: &str, unit_index: usize) -> Result<Option<u64>, String> {
    let t = text.trim().to_ascii_lowercase().replace(',', ".");
    if t.is_empty() || t == "any" {
        return Ok(None);
    }
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let mult = match unit.trim() {
        "" => UNITS.get(unit_index).map(|u| u.1).unwrap_or(MB),
        "b" | "byte" | "bytes" => 1,
        "k" | "kb" => KB,
        "m" | "mb" => MB,
        "g" | "gb" => GB,
        "t" | "tb" => TB,
        _ => {
            return Err(format!(
                "\"{}\" is not a size. Type a number such as 200 or 1.5.",
                text.trim()
            ))
        }
    };
    let value: f64 = num.parse().map_err(|_| {
        format!(
            "\"{}\" is not a size. Type a number such as 200 or 1.5.",
            text.trim()
        )
    })?;
    let bytes = value * mult as f64;
    if !bytes.is_finite() || bytes < 0.0 || bytes > 9.0e18 {
        return Err("That size is too large.".into());
    }
    Ok(Some(bytes.round() as u64))
}

/// Joins the active filter query and the size limit into one filter query.
pub fn combine(filter: Option<String>, limit: &SizeLimit) -> Option<String> {
    match (filter, limit.to_query()) {
        (None, None) => None,
        (Some(f), None) => Some(f),
        (None, Some(l)) => Some(l),
        (Some(f), Some(l)) => Some(format!("<{f}> {l}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_are_parsed() {
        assert_eq!(parse_input("", 1), Ok(None));
        assert_eq!(parse_input(" any ", 1), Ok(None));
        assert_eq!(parse_input("200", 1), Ok(Some(200 * MB)));
        assert_eq!(parse_input("1.5", 2), Ok(Some(3 * GB / 2)));
        assert_eq!(parse_input("1,5", 2), Ok(Some(3 * GB / 2)));
        assert_eq!(parse_input("700kb", 2), Ok(Some(700 * KB)));
        assert_eq!(parse_input("2 TB", 0), Ok(Some(2 * TB)));
        assert_eq!(parse_input("12 b", 1), Ok(Some(12)));
        assert!(parse_input("abc", 1).is_err());
        assert!(parse_input("5 parsecs", 1).is_err());
        assert!(parse_input("-3", 1).is_err());
        assert!(parse_input("1e30", 3).is_err());
    }

    #[test]
    fn labels_and_amounts() {
        assert_eq!(fmt_amount(200 * MB), "200 MB");
        assert_eq!(fmt_amount(3 * GB / 2), "1.5 GB");
        assert_eq!(fmt_amount(700), "700 B");
        assert_eq!(split_amount(200 * MB), ("200".to_string(), 1));
        assert_eq!(split_amount(512), ("0.5".to_string(), 0));
        let l = SizeLimit {
            min: Some(200 * MB),
            ..Default::default()
        };
        assert_eq!(l.label(), "≥ 200 MB");
        let l = SizeLimit {
            min: Some(GB),
            max: Some(10 * MB),
            folders_too: false,
        };
        assert_eq!(l.label(), "10 MB – 1 GB");
        assert!(!SizeLimit::default().is_active());
        assert_eq!(SizeLimit::default().to_query(), None);
    }

    /// The limit, ANDed with typed `size:` terms and filters, on a small index.
    #[test]
    fn combines_with_the_query_and_keeps_folders() {
        use crate::engine::{search_now, SearchRequest};
        use crate::index::{attr, Excludes, Index, Meta, VolumeBuilder, VolumeKind, VolumeMeta};
        use crate::query::{SearchOptions, SortKey};
        let mut b = VolumeBuilder::new(VolumeMeta::new("T:", VolumeKind::NtfsWalk));
        b.set_root_frn(5);
        b.push(10, 5, "Films", attr::DIRECTORY, Meta::default());
        for (i, (name, size)) in [
            ("small.mp4", 5 * MB),
            ("mid.mp4", 250 * MB),
            ("big.mp4", 3 * GB),
            ("notes.txt", 300 * MB),
        ]
        .into_iter()
        .enumerate()
        {
            b.push(
                11 + i as u64,
                10,
                name,
                0,
                Meta {
                    size,
                    mtime: 5,
                    ctime: 4,
                },
            );
        }
        let index = Index {
            volumes: vec![b.finish(&Excludes::default(), true)],
            epoch: 1,
            ..Default::default()
        };
        let names = |text: &str, limit: SizeLimit, filter: Option<&str>| {
            let req = SearchRequest {
                id: 1,
                text: text.into(),
                filter: combine(filter.map(str::to_string), &limit),
                options: SearchOptions::default(),
                sort: SortKey::Name,
                ascending: true,
                then_by: Vec::new(),
            };
            let r = search_now(&index, &req);
            assert!(r.error.is_none(), "{:?}", r.error);
            let mut n: Vec<String> = index_names(&index, &r.hits);
            n.sort();
            n
        };
        let at_least_200 = SizeLimit {
            min: Some(200 * MB),
            ..Default::default()
        };
        // Folders stay; small files go.
        assert_eq!(
            names("", at_least_200, None),
            ["Films", "big.mp4", "mid.mp4", "notes.txt"]
        );
        // With folders hidden too.
        let strict = SizeLimit {
            folders_too: true,
            ..at_least_200
        };
        assert_eq!(names("", strict, None), ["big.mp4", "mid.mp4", "notes.txt"]);
        // ANDed with a typed size: term and with a filter.
        assert_eq!(names("size:<1gb", strict, None), ["mid.mp4", "notes.txt"]);
        assert_eq!(names("", strict, Some("ext:mp4")), ["big.mp4", "mid.mp4"]);
        assert_eq!(
            names("", strict, Some("ext:mp4|ext:txt")),
            ["big.mp4", "mid.mp4", "notes.txt"]
        );
        // A range, given either way round.
        let range = SizeLimit {
            min: Some(GB),
            max: Some(100 * MB),
            folders_too: true,
        };
        assert_eq!(names("", range, None), ["mid.mp4", "notes.txt"]);
        let at_most = SizeLimit {
            max: Some(10 * MB),
            ..Default::default()
        };
        assert_eq!(names("", at_most, None), ["Films", "small.mp4"]);
    }

    fn index_names(index: &crate::index::Index, hits: &[crate::index::Hit]) -> Vec<String> {
        hits.iter().map(|h| index.name(*h).to_string()).collect()
    }

    #[test]
    fn settings_round_trip() {
        let l = SizeLimit {
            min: Some(200 * MB),
            max: None,
            folders_too: true,
        };
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<SizeLimit>(&json).unwrap(), l);
        assert_eq!(
            serde_json::from_str::<SizeLimit>("{}").unwrap(),
            SizeLimit::default()
        );
    }
}
