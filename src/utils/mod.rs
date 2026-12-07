//! Small, dependency-free helpers shared by every layer.

use std::time::{SystemTime, UNIX_EPOCH};

/// Remove ANSI escape sequences (SGR colours, cursor control, OSC hyperlinks) from kernel text.
///
/// Jupyter tracebacks are frequently colourised; egui renders the codes literally, so outputs are
/// stripped before display.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            // CSI: ESC [ ... final byte in @..~
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            }
            // OSC: ESC ] ... (BEL | ESC \)
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\u{7}' {
                        break;
                    }
                    if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Two-byte escape (e.g. ESC ( B).
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

/// Shorten `input` to at most `max_chars` characters, appending an ellipsis when cut.
pub fn truncate(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let mut out = String::new();
    for _ in 0..max_chars {
        match chars.next() {
            Some(ch) => out.push(ch),
            None => return out,
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// Current UTC time as RFC3339 with milliseconds, the format Jupyter headers use.
pub fn now_rfc3339() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = elapsed.as_secs() as i64;
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60,
        elapsed.subsec_millis()
    )
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 → (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

/// Install the tracing subscriber once. `CELLCRAFT_LOG` overrides the filter, like `RUST_LOG`.
pub fn init_tracing() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_env("CELLCRAFT_LOG")
        .unwrap_or_else(|_| EnvFilter::new("cellcraft=info,kernel=info,warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_sgr_and_osc_sequences() {
        let raw = "\u{1b}[31mValueError\u{1b}[0m: boom \u{1b}]8;;http://x\u{7}link\u{1b}]8;;\u{7}";
        assert_eq!(strip_ansi(raw), "ValueError: boom link");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
        assert_eq!(truncate("日本語テキスト", 3), "日本語…");
    }

    #[test]
    fn timestamp_is_rfc3339_utc() {
        let stamp = now_rfc3339();
        assert_eq!(stamp.len(), 24, "{stamp}");
        assert!(stamp.ends_with('Z'));
        assert_eq!(&stamp[4..5], "-");
        assert_eq!(&stamp[10..11], "T");
        assert!(stamp.starts_with("20"), "{stamp}");
    }

    #[test]
    fn civil_dates_match_known_points() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
    }
}

/// The module a failed import names, if the traceback says one is missing.
///
/// Only a plain top-level name is returned (`sklearn.utils` becomes `sklearn`), because that is what
/// `pip install` takes.
pub fn missing_module(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let rest = if let Some(rest) = line.strip_prefix("ModuleNotFoundError: No module named ") {
            rest
        } else if let Some(rest) = line.strip_prefix("ImportError: No module named ") {
            rest
        } else {
            continue;
        };
        let name = rest.trim().trim_matches(|ch| ch == '\'' || ch == '"');
        let name = name.split('.').next().unwrap_or(name).trim();
        if !name.is_empty() && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
            return Some(name.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod missing_module_tests {
    use super::missing_module;

    #[test]
    fn the_missing_package_is_read_from_the_traceback() {
        let text = "Traceback (most recent call last):\n  File \"<stdin>\", line 1\n\
                    ModuleNotFoundError: No module named 'pandas'";
        assert_eq!(missing_module(text).as_deref(), Some("pandas"));
        assert_eq!(
            missing_module("ModuleNotFoundError: No module named 'sklearn.utils'").as_deref(),
            Some("sklearn")
        );
        assert_eq!(
            missing_module("ImportError: No module named seaborn").as_deref(),
            Some("seaborn")
        );
    }

    #[test]
    fn other_errors_do_not_look_like_a_missing_package() {
        assert_eq!(missing_module("ValueError: no module named here"), None);
        assert_eq!(missing_module("ModuleNotFoundError: No module named ''"), None);
        assert_eq!(missing_module(""), None);
    }
}
