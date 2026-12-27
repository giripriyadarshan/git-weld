//! `.git-weld.log`: one JSON object per line for every decision a provider
//! made (and any non-overlapping diverged items combined by the line merge),
//! so that editor plugins can show the reasoning next to the code.
//!
//! The driver appends to the configured log path (default `.git-weld.log` in
//! its working directory, which is the top of the work tree when Git runs it).
//! Records are only ever appended, with optional size-based rotation to
//! `<path>.1`.

use crate::provider::MergeAction;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const FILE_NAME: &str = ".git-weld.log";
pub(crate) const DEFAULT_MAX_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    /// When the merge ran, in UTC (RFC 3339), such as `2026-10-12T14:42:27Z`.
    pub(crate) time: String,
    /// The logical path of the merged file (`%P`).
    pub(crate) file: String,
    /// The chunk's number in the file, from 1.
    pub(crate) chunk: usize,
    /// The paths of the chunk's items, such as `impl Counter > fn get`.
    pub(crate) items: Vec<String>,
    /// Where the chunk is in the merged file, 1-based and inclusive: the
    /// chosen side's code when resolved, the conflict markers otherwise.
    pub(crate) lines: Option<Lines>,
    pub(crate) provider: String,
    pub(crate) decision: MergeAction,
    pub(crate) confidence: f64,
    pub(crate) reason: String,
    /// Whether git-weld replaced the chunk with the chosen side's code.
    pub(crate) resolved: bool,
    /// Whether the decision came from the local decision cache.
    pub(crate) cached: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct CombinedRecord {
    pub(crate) time: String,
    pub(crate) kind: &'static str,
    pub(crate) file: String,
    pub(crate) item: String,
    pub(crate) divergence: &'static str,
    pub(crate) lines: Option<Lines>,
    pub(crate) note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct ParsedCombinedRecord {
    pub(crate) time: String,
    pub(crate) file: String,
    pub(crate) item: String,
    pub(crate) divergence: String,
    pub(crate) lines: Option<Lines>,
    pub(crate) note: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ParsedEntry {
    Decision(Record),
    Combined(ParsedCombinedRecord),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lines {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

impl From<RangeInclusive<usize>> for Lines {
    fn from(lines: RangeInclusive<usize>) -> Self {
        Self {
            start: *lines.start(),
            end: *lines.end(),
        }
    }
}

/// Parses a single JSON Lines entry from `.git-weld.log` into either a
/// decision record or a combined-item record.
pub(crate) fn parse_jsonl_line(line: &str) -> Result<ParsedEntry, String> {
    let value: serde_json::Value =
        serde_json::from_str(line).map_err(|error| format!("malformed JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "expected a JSON object".to_owned())?;
    match object.get("kind") {
        None | Some(serde_json::Value::Null) => serde_json::from_value(value)
            .map(ParsedEntry::Decision)
            .map_err(|error| format!("invalid decision record: {error}")),
        Some(serde_json::Value::String(kind)) if kind == "combined" => {
            serde_json::from_value(value)
                .map(ParsedEntry::Combined)
                .map_err(|error| format!("invalid combined-item record: {error}"))
        }
        Some(other) => Err(format!("unsupported log record kind `{other}`")),
    }
}

/// Appends `records` to the log at `path` in a single write, rotating `path`
/// to `<path>.1` when appending would exceed `max_bytes` (if `Some(limit)`
/// with `limit > 0`).
pub(crate) fn append_with_rotation<T: Serialize>(
    path: &Path,
    records: &[T],
    max_bytes: Option<u64>,
) -> io::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    refuse_symlink(path)?;

    let mut buffer = Vec::new();
    for record in records {
        serde_json::to_writer(&mut buffer, record)?;
        buffer.push(b'\n');
    }

    if let Some(limit) = max_bytes.filter(|&limit| limit > 0)
        && let Ok(metadata) = fs::symlink_metadata(path)
        && metadata.is_file()
        && metadata.len() > 0
        && metadata.len().saturating_add(buffer.len() as u64) > limit
    {
        let rotated = rotated_path(path);
        refuse_symlink(&rotated)?;
        #[cfg(windows)]
        if rotated.exists() {
            fs::remove_file(&rotated)?;
        }
        fs::rename(path, &rotated)?;
    }

    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&buffer)
}

fn refuse_symlink(path: &Path) -> io::Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && metadata.file_type().is_symlink()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to write through a symlink",
        ));
    }
    Ok(())
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".1");
    PathBuf::from(name)
}

#[cfg(test)]
fn append(path: &Path, records: &[Record]) -> io::Result<()> {
    append_with_rotation(path, records, None)
}

/// The current time in UTC, formatted as RFC 3339.
pub(crate) fn now() -> String {
    timestamp(SystemTime::now())
}

fn timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let (year, month, day, hour, minute, second) = timestamp_parts(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn timestamp_parts(seconds: u64) -> (u64, u64, u64, u64, u64, u64) {
    let (days, second_of_day) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        second_of_day / 3600,
        second_of_day % 3600 / 60,
        second_of_day % 60,
    )
}

// Howard Hinnant's `civil_from_days`: the Gregorian date `days` after
// 1970-01-01.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let days = days + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};
    use tempfile::tempdir;

    fn at(seconds: u64) -> String {
        timestamp(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    fn record(chunk: usize, resolved: bool) -> Record {
        Record {
            time: "2026-10-12T14:42:27Z".to_owned(),
            file: "src/lib.rs".to_owned(),
            chunk,
            items: vec!["fn alpha".to_owned()],
            lines: Some(Lines::from(4..=6)),
            provider: "mock".to_owned(),
            decision: MergeAction::TakeOurs,
            confidence: 0.99,
            reason: "ours supersedes theirs".to_owned(),
            resolved,
            cached: false,
        }
    }

    #[test]
    fn formats_times_as_rfc_3339_in_utc() {
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(1_791_816_147), "2026-10-12T14:42:27Z");
        assert_eq!(at(1_709_251_199), "2024-02-29T23:59:59Z");
        assert_eq!(at(951_868_800), "2000-03-01T00:00:00Z");
        assert_eq!(now().len(), "2026-10-12T14:42:27Z".len());
    }

    #[test]
    fn appends_one_json_object_per_line() {
        let directory = tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);

        append(&path, &[record(1, true)]).unwrap();
        append(&path, &[]).unwrap();
        append(&path, &[record(2, false), record(3, false)]).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            serde_json::json!({
                "time": "2026-10-12T14:42:27Z",
                "file": "src/lib.rs",
                "chunk": 1,
                "items": ["fn alpha"],
                "lines": {"start": 4, "end": 6},
                "provider": "mock",
                "decision": "TakeOurs",
                "confidence": 0.99,
                "reason": "ours supersedes theirs",
                "resolved": true,
                "cached": false,
            })
        );
        assert_eq!(lines[2]["chunk"], 3);
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn appends_combined_records_and_creates_parent_directories() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("logs/nested/weld.log");
        let combined = CombinedRecord {
            time: "2026-10-12T14:42:27Z".to_owned(),
            kind: "combined",
            file: "src/lib.rs".to_owned(),
            item: "fn alpha".to_owned(),
            divergence: "BothModified",
            lines: Some(Lines::from(1..=6)),
            note: "both sides changed fn alpha".to_owned(),
        };

        append_with_rotation(&path, &[combined], None).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(parsed["kind"], "combined");
        assert_eq!(parsed["item"], "fn alpha");
        assert_eq!(parsed["divergence"], "BothModified");
        assert_eq!(parsed["lines"], serde_json::json!({"start": 1, "end": 6}));
    }

    #[test]
    fn rotates_log_when_size_limit_would_be_exceeded() {
        let directory = tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let first = record(1, true);
        let second = record(2, false);
        let single_len = serde_json::to_vec(&first).unwrap().len() as u64 + 1;

        append_with_rotation(&path, &[first], Some(single_len)).unwrap();
        assert!(path.is_file());
        assert!(!rotated_path(&path).exists());

        append_with_rotation(&path, &[second], Some(single_len)).unwrap();
        assert!(path.is_file());
        assert!(rotated_path(&path).is_file());
        let active: serde_json::Value =
            serde_json::from_str(fs::read_to_string(&path).unwrap().trim()).unwrap();
        let backup: serde_json::Value =
            serde_json::from_str(fs::read_to_string(rotated_path(&path)).unwrap().trim()).unwrap();
        assert_eq!(active["chunk"], 2);
        assert_eq!(backup["chunk"], 1);
    }

    #[test]
    fn does_not_create_the_log_without_records() {
        let directory = tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);

        append(&path, &[]).unwrap();

        assert!(!path.exists());
    }

    #[test]
    fn reports_directory_path_it_cannot_write() {
        let directory = tempdir().unwrap();
        let log_dir = directory.path().join(FILE_NAME);
        fs::create_dir(&log_dir).unwrap();

        let error = append(&log_dir, &[record(1, true)]);

        assert!(error.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_write_or_rotate_through_a_symlink() {
        let directory = tempdir().unwrap();
        let target = directory.path().join("outside.txt");
        fs::write(&target, "unchanged\n").unwrap();
        let link = directory.path().join(FILE_NAME);
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let error = append(&link, &[record(1, true)]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_to_string(&target).unwrap(), "unchanged\n");

        fs::remove_file(&link).unwrap();
        let rec = record(1, true);
        let single_len = serde_json::to_vec(&rec).unwrap().len() as u64 + 1;
        append_with_rotation(&link, std::slice::from_ref(&rec), Some(single_len)).unwrap();
        std::os::unix::fs::symlink(&target, rotated_path(&link)).unwrap();

        let rotate_error = append_with_rotation(&link, &[rec], Some(single_len)).unwrap_err();
        assert_eq!(rotate_error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_to_string(&target).unwrap(), "unchanged\n");
    }

    #[test]
    fn parses_decision_and_combined_jsonl_lines_and_rejects_invalid_entries() {
        let decision_json = serde_json::to_string(&record(1, true)).unwrap();
        assert_eq!(
            parse_jsonl_line(&decision_json).unwrap(),
            ParsedEntry::Decision(record(1, true))
        );

        let combined = CombinedRecord {
            time: "2026-10-12T14:42:27Z".to_owned(),
            kind: "combined",
            file: "src/lib.rs".to_owned(),
            item: "fn alpha".to_owned(),
            divergence: "BothModified",
            lines: Some(Lines::from(1..=6)),
            note: "merged line by line".to_owned(),
        };
        let combined_json = serde_json::to_string(&combined).unwrap();
        assert_eq!(
            parse_jsonl_line(&combined_json).unwrap(),
            ParsedEntry::Combined(ParsedCombinedRecord {
                time: "2026-10-12T14:42:27Z".to_owned(),
                file: "src/lib.rs".to_owned(),
                item: "fn alpha".to_owned(),
                divergence: "BothModified".to_owned(),
                lines: Some(Lines::from(1..=6)),
                note: "merged line by line".to_owned(),
            })
        );

        assert!(parse_jsonl_line("not json").is_err());
        assert!(parse_jsonl_line("[1, 2, 3]").is_err());
        assert!(
            parse_jsonl_line(r#"{"kind":"unknown","file":"src/lib.rs"}"#)
                .unwrap_err()
                .contains("unsupported log record kind")
        );
    }
}

#[cfg(kani)]
mod verification {
    use super::*;

    fn is_leap_year(year: u64) -> bool {
        (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
    }

    fn days_in_month(year: u64, month: u64) -> u64 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap_year(year) => 29,
            2 => 28,
            _ => unreachable!(),
        }
    }

    #[kani::proof]
    fn prove_civil_from_days_valid_and_monotonic_over_gregorian_cycles() {
        let days: u64 = kani::any();
        kani::assume(days < 146_097 * 2);
        let (year, month, day) = civil_from_days(days);
        assert!(year >= 1970);
        assert!((1..=12).contains(&month));
        assert!(day >= 1 && day <= days_in_month(year, month));
        assert!((year, month, day) < civil_from_days(days + 1));
    }

    #[kani::proof]
    fn prove_timestamp_parts_bounds_for_all_u64() {
        let seconds: u64 = kani::any();
        let (year, month, day, hour, minute, second) = timestamp_parts(seconds);
        assert!(year >= 1970);
        assert!((1..=12).contains(&month));
        assert!((1..=31).contains(&day));
        assert!(hour < 24);
        assert!(minute < 60);
        assert!(second < 60);
    }
}
