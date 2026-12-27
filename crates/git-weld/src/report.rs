//! Forge-agnostic summary report built from `.git-weld.log` and optional
//! Git unmerged index inspection.

use crate::{
    log::{self, Lines, ParsedEntry},
    provider::MergeAction,
};
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
    fs,
    io::ErrorKind,
    path::Path,
    process::{Command, Stdio},
};

const MAX_REASON_CHARS: usize = 240;

/// Output format for `git-weld report`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ReportFormat {
    Markdown,
    Json,
}

/// 1-based inclusive line range in the merged file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ReportLines {
    pub start: usize,
    pub end: usize,
}

impl From<Lines> for ReportLines {
    fn from(lines: Lines) -> Self {
        Self {
            start: lines.start,
            end: lines.end,
        }
    }
}

/// Deduplicated chunk decision entry in [`MergeReport`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReportDecision {
    pub time: String,
    pub file: String,
    pub chunk: usize,
    pub items: Vec<String>,
    pub lines: Option<ReportLines>,
    pub provider: String,
    pub decision: MergeAction,
    pub confidence: f64,
    pub reason: String,
    pub resolved: bool,
    pub cached: bool,
}

/// Deduplicated non-overlapping diverged item entry in [`MergeReport`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReportCombinedItem {
    pub time: String,
    pub file: String,
    pub item: String,
    pub divergence: String,
    pub lines: Option<ReportLines>,
    pub note: String,
}

/// Structured summary produced by [`build_report`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MergeReport {
    pub total_chunks: usize,
    pub resolved_chunks: usize,
    pub unresolved_chunks: usize,
    pub cached_chunks: usize,
    pub files_decided: usize,
    pub combined_items_count: usize,
    pub all_resolved: bool,
    pub unmerged_files: Vec<String>,
    pub unlogged_unmerged_files: Vec<String>,
    pub decisions: Vec<ReportDecision>,
    pub combined_items: Vec<ReportCombinedItem>,
}

/// Options for [`build_report`].
#[derive(Clone, Copy, Debug)]
pub struct ReportOptions<'a> {
    pub repo: &'a Path,
    pub log_path: Option<&'a Path>,
    pub since: Option<&'a str>,
    pub allow_missing: bool,
    pub no_git: bool,
}

/// Validates a strict UTC RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn validate_rfc3339_utc(value: &str) -> Result<(), &'static str> {
    validate_rfc3339_utc_bytes(value.as_bytes())
}

fn validate_rfc3339_utc_bytes(bytes: &[u8]) -> Result<(), &'static str> {
    const MSG: &str = "timestamp must be UTC RFC 3339 in YYYY-MM-DDTHH:MM:SSZ format";
    if bytes.len() != 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
    {
        return Err(MSG);
    }
    let year = parse_digits(&bytes[0..4]).ok_or(MSG)?;
    let month = parse_digits(&bytes[5..7]).ok_or(MSG)?;
    let day = parse_digits(&bytes[8..10]).ok_or(MSG)?;
    let hour = parse_digits(&bytes[11..13]).ok_or(MSG)?;
    let minute = parse_digits(&bytes[14..16]).ok_or(MSG)?;
    let second = parse_digits(&bytes[17..19]).ok_or(MSG)?;

    if year < 1970 || !(1..=12).contains(&month) || hour >= 24 || minute >= 60 || second >= 60 {
        return Err(MSG);
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err(MSG);
    }
    Ok(())
}

fn parse_digits(slice: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for &byte in slice {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    Some(value)
}

fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Parses `.git-weld.log`, deduplicates newest records, and optionally reads
/// unmerged file paths from Git.
pub fn build_report(options: &ReportOptions<'_>, work_dir: &Path) -> Result<MergeReport> {
    let repo_dir = if options.repo.is_absolute() {
        options.repo.to_path_buf()
    } else {
        work_dir.join(options.repo)
    };
    let log_file = crate::resolve_log_path(&repo_dir, options.log_path);

    if let Some(since) = options.since {
        validate_rfc3339_utc(since).map_err(anyhow::Error::msg)?;
    }

    let content = match fs::read_to_string(&log_file) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound && options.allow_missing => String::new(),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to read decision log at {}", log_file.display()));
        }
    };

    let mut decisions_map: BTreeMap<(String, usize), ReportDecision> = BTreeMap::new();
    let mut combined_map: BTreeMap<(String, String), ReportCombinedItem> = BTreeMap::new();

    for (index, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry = match log::parse_jsonl_line(trimmed) {
            Ok(parsed) => parsed,
            Err(error) => bail!(
                "invalid JSONL record at {}:{}: {error}",
                log_file.display(),
                index + 1
            ),
        };
        match entry {
            ParsedEntry::Decision(record) => {
                if options
                    .since
                    .is_some_and(|since| record.time.as_str() < since)
                {
                    continue;
                }
                let key = (record.file.clone(), record.chunk);
                decisions_map.insert(
                    key,
                    ReportDecision {
                        time: record.time,
                        file: record.file,
                        chunk: record.chunk,
                        items: record.items,
                        lines: record.lines.map(ReportLines::from),
                        provider: record.provider,
                        decision: record.decision,
                        confidence: record.confidence,
                        reason: record.reason,
                        resolved: record.resolved,
                        cached: record.cached,
                    },
                );
            }
            ParsedEntry::Combined(combined) => {
                if options
                    .since
                    .is_some_and(|since| combined.time.as_str() < since)
                {
                    continue;
                }
                let key = (combined.file.clone(), combined.item.clone());
                combined_map.insert(
                    key,
                    ReportCombinedItem {
                        time: combined.time,
                        file: combined.file,
                        item: combined.item,
                        divergence: combined.divergence,
                        lines: combined.lines.map(ReportLines::from),
                        note: combined.note,
                    },
                );
            }
        }
    }

    let decisions: Vec<ReportDecision> = decisions_map.into_values().collect();
    let combined_items: Vec<ReportCombinedItem> = combined_map.into_values().collect();

    let unmerged_files = if options.no_git {
        Vec::new()
    } else {
        collect_unmerged_files(&repo_dir)
    };

    let total_chunks = decisions.len();
    let resolved_chunks = decisions.iter().filter(|entry| entry.resolved).count();
    let unresolved_chunks = total_chunks.saturating_sub(resolved_chunks);
    let cached_chunks = decisions.iter().filter(|entry| entry.cached).count();
    let files_decided = decisions
        .iter()
        .map(|entry| entry.file.as_str())
        .collect::<HashSet<_>>()
        .len();
    let combined_items_count = combined_items.len();

    let unresolved_logged_files: HashSet<&str> = decisions
        .iter()
        .filter(|entry| !entry.resolved)
        .map(|entry| entry.file.as_str())
        .collect();
    let unlogged_unmerged_files: Vec<String> = unmerged_files
        .iter()
        .filter(|path| !unresolved_logged_files.contains(path.as_str()))
        .cloned()
        .collect();
    let all_resolved = unresolved_chunks == 0 && unmerged_files.is_empty();

    Ok(MergeReport {
        total_chunks,
        resolved_chunks,
        unresolved_chunks,
        cached_chunks,
        files_decided,
        combined_items_count,
        all_resolved,
        unmerged_files,
        unlogged_unmerged_files,
        decisions,
        combined_items,
    })
}

fn collect_unmerged_files(repo_dir: &Path) -> Vec<String> {
    let inside = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(repo_dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(inside) = inside else {
        return Vec::new();
    };
    if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return Vec::new();
    }

    let output = Command::new("git")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(repo_dir)
        .args(["diff", "--name-only", "--diff-filter=U", "-z"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let mut files: Vec<String> = output
        .stdout
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf8_lossy(entry).into_owned())
        .collect();
    files.sort();
    files.dedup();
    files
}

impl MergeReport {
    /// Formats the report as safe GitHub-flavored Markdown.
    pub fn format_markdown(&self) -> String {
        let mut out = String::new();
        if self.total_chunks == 0
            && self.unmerged_files.is_empty()
            && self.combined_items_count == 0
        {
            let _ = writeln!(out, "No conflict decisions or combined items recorded.");
            return out;
        }

        if self.all_resolved {
            if self.total_chunks == 0 {
                let _ = writeln!(
                    out,
                    "No conflict chunks required model decisions; {} were combined line by line.",
                    plural(self.combined_items_count, "diverged item")
                );
            } else {
                let _ = writeln!(
                    out,
                    "git-weld resolved all {} across {} with valid syntax.",
                    plural(self.total_chunks, "chunk"),
                    plural(self.files_decided, "file")
                );
            }
        } else if self.total_chunks == 0 {
            let _ = writeln!(
                out,
                "git-weld recorded no chunk decisions; {} require manual resolution.",
                plural(self.unmerged_files.len(), "unmerged file")
            );
        } else if self.unresolved_chunks == 0 {
            let _ = writeln!(
                out,
                "git-weld resolved all {} across {}; {} still require manual resolution.",
                plural(self.total_chunks, "chunk"),
                plural(self.files_decided, "file"),
                plural(self.unmerged_files.len(), "unmerged file")
            );
        } else if self.unmerged_files.is_empty() {
            let _ = writeln!(
                out,
                "git-weld resolved {} of {}; {} require manual resolution.",
                self.resolved_chunks,
                plural(self.total_chunks, "chunk"),
                plural(self.unresolved_chunks, "chunk")
            );
        } else {
            let _ = writeln!(
                out,
                "git-weld resolved {} of {}; {} and {} require manual resolution.",
                self.resolved_chunks,
                plural(self.total_chunks, "chunk"),
                plural(self.unresolved_chunks, "chunk"),
                plural(self.unmerged_files.len(), "unmerged file")
            );
        }

        let _ = writeln!(out);
        let _ = writeln!(out, "- Resolved chunks: {}", self.resolved_chunks);
        let _ = writeln!(
            out,
            "- Manual resolution chunks: {}",
            self.unresolved_chunks
        );
        let _ = writeln!(out, "- Cached decisions: {}", self.cached_chunks);
        let _ = writeln!(out, "- Combined items: {}", self.combined_items_count);
        let _ = writeln!(out, "- Unmerged files: {}", self.unmerged_files.len());

        if !self.decisions.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "### Chunk Decisions");
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "| File | Chunk | Items | Lines | Provider | Decision | Confidence | Status | Reason |"
            );
            let _ = writeln!(
                out,
                "|------|------:|-------|-------|----------|----------|-----------:|--------|--------|"
            );
            for decision in &self.decisions {
                let file = format_code_span(&decision.file, true);
                let items = if decision.items.is_empty() {
                    "-".to_owned()
                } else {
                    decision
                        .items
                        .iter()
                        .map(|item| format_code_span(item, true))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let lines = format_lines(decision.lines);
                let provider_raw = if decision.cached {
                    format!("{} (cached)", decision.provider)
                } else {
                    decision.provider.clone()
                };
                let provider = sanitize_table_cell(&provider_raw, 64);
                let confidence = format_confidence(decision.confidence);
                let status = if decision.resolved {
                    "Resolved"
                } else {
                    "Manual resolution"
                };
                let reason = sanitize_table_cell(&decision.reason, MAX_REASON_CHARS);
                let _ = writeln!(
                    out,
                    "| {file} | {} | {items} | {lines} | {provider} | {} | {confidence} | {status} | {reason} |",
                    decision.chunk, decision.decision
                );
            }
        }

        if !self.unlogged_unmerged_files.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "### Other Unmerged Files");
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "These files remain unmerged without a decision log entry (unsupported extension, syntax error fallback, conflict outside every item, or tree-level conflict):"
            );
            let _ = writeln!(out);
            for path in &self.unlogged_unmerged_files {
                let _ = writeln!(out, "- {}", format_code_span(path, false));
            }
        }

        if !self.combined_items.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "### Non-Overlapping Combined Items");
            let _ = writeln!(out);
            let _ = writeln!(out, "| File | Item | Divergence | Lines | Note |");
            let _ = writeln!(out, "|------|------|------------|-------|------|");
            for item in &self.combined_items {
                let file = format_code_span(&item.file, true);
                let name = format_code_span(&item.item, true);
                let divergence = sanitize_table_cell(&item.divergence, 64);
                let lines = format_lines(item.lines);
                let note = sanitize_table_cell(&item.note, MAX_REASON_CHARS);
                let _ = writeln!(out, "| {file} | {name} | {divergence} | {lines} | {note} |");
            }
        }

        out
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn format_lines(lines: Option<ReportLines>) -> String {
    match lines {
        Some(range) if range.start == range.end => range.start.to_string(),
        Some(range) => format!("{}-{}", range.start, range.end),
        None => "-".to_owned(),
    }
}

fn format_confidence(value: f64) -> String {
    let raw = format!("{value:.4}");
    let trimmed = raw.trim_end_matches('0');
    let (int_part, frac_part) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    if frac_part.len() < 2 {
        format!("{value:.2}")
    } else {
        format!("{int_part}.{frac_part}")
    }
}

/// Normalizes whitespace/control characters, truncates safely at a UTF-8
/// boundary, and escapes GFM table delimiters, HTML tags, Markdown links,
/// bare HTTP/HTTPS autolinks, and `@mentions`.
pub(crate) fn sanitize_table_cell(text: &str, max_chars: usize) -> String {
    let mut normalized = String::new();
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !normalized.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                normalized.push(' ');
                pending_space = false;
            }
            normalized.push(ch);
        }
    }

    let truncated = truncate_chars(&normalized, max_chars);
    let mut out = String::with_capacity(truncated.len());
    let bytes = truncated.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let rest = &bytes[index..];
        if let Some(prefix_len) = scheme_prefix_len(rest) {
            out.push_str(&truncated[index..index + prefix_len]);
            out.push_str("&#58;//");
            index += prefix_len + 3;
            continue;
        }
        let ch = truncated[index..].chars().next().expect("valid utf-8 char");
        match escape_cell_char(ch) {
            Some(escaped) => out.push_str(escaped),
            None => out.push(ch),
        }
        index += ch.len_utf8();
    }
    out
}

fn scheme_prefix_len(bytes: &[u8]) -> Option<usize> {
    if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        Some(5)
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        Some(4)
    } else {
        None
    }
}

fn escape_cell_char(ch: char) -> Option<&'static str> {
    match ch {
        '|' => Some(r"\|"),
        '<' => Some("&lt;"),
        '>' => Some("&gt;"),
        '[' => Some(r"\["),
        ']' => Some(r"\]"),
        '@' => Some("@\u{200B}"),
        _ => None,
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    if max_chars < 3 {
        return text.chars().take(max_chars).collect();
    }
    let mut out: String = text.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

fn format_code_span(text: &str, in_table: bool) -> String {
    let mut clean = String::new();
    for ch in text.chars() {
        if ch.is_control() || matches!(ch, '\n' | '\r' | '\t') {
            clean.push(' ');
        } else if in_table && ch == '|' {
            clean.push_str(r"\|");
        } else {
            clean.push(ch);
        }
    }
    let mut max_run = 0usize;
    let mut run = 0usize;
    for ch in clean.chars() {
        if ch == '`' {
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    let pad = clean.starts_with('`')
        || clean.ends_with('`')
        || (clean.len() >= 2 && clean.starts_with(' ') && clean.ends_with(' '));
    if pad {
        format!("{fence} {clean} {fence}")
    } else {
        format!("{fence}{clean}{fence}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::{CombinedRecord, Record, append_with_rotation};
    use tempfile::tempdir;

    fn sample_record(time: &str, file: &str, chunk: usize, resolved: bool, cached: bool) -> Record {
        Record {
            time: time.to_owned(),
            file: file.to_owned(),
            chunk,
            items: vec!["fn alpha".to_owned()],
            lines: Some(Lines::from(1..=5)),
            provider: "mock".to_owned(),
            decision: if resolved {
                MergeAction::TakeOurs
            } else {
                MergeAction::Manual
            },
            confidence: if resolved { 0.985 } else { 0.6 },
            reason: "reason".to_owned(),
            resolved,
            cached,
        }
    }

    #[test]
    fn validates_strict_rfc3339_utc_timestamps() {
        assert!(validate_rfc3339_utc("2026-12-27T00:00:00Z").is_ok());
        assert!(validate_rfc3339_utc("2024-02-29T23:59:59Z").is_ok());
        assert!(validate_rfc3339_utc("2025-02-29T00:00:00Z").is_err());
        assert!(validate_rfc3339_utc("1969-12-31T23:59:59Z").is_err());
        assert!(validate_rfc3339_utc("2026-12-27T24:00:00Z").is_err());
        assert!(validate_rfc3339_utc("2026-12-27T12:00:00+01:00").is_err());
        assert!(validate_rfc3339_utc("not-a-timestamp").is_err());
    }

    #[test]
    fn deduplicates_newest_records_and_filters_by_since() {
        let dir = tempdir().unwrap();
        let log_path = dir.path().join(".git-weld.log");
        let old = sample_record("2026-12-01T00:00:00Z", "src/old.rs", 1, false, false);
        let first = sample_record("2026-12-27T10:00:00Z", "src/lib.rs", 1, false, false);
        let newer = sample_record("2026-12-27T10:05:00Z", "src/lib.rs", 1, true, true);
        let combined_old = CombinedRecord {
            time: "2026-12-27T10:00:00Z".to_owned(),
            kind: "combined",
            file: "src/lib.rs".to_owned(),
            item: "fn beta".to_owned(),
            divergence: "BothModified",
            lines: Some(Lines::from(8..=12)),
            note: "first note".to_owned(),
        };
        let combined_new = CombinedRecord {
            time: "2026-12-27T10:06:00Z".to_owned(),
            kind: "combined",
            file: "src/lib.rs".to_owned(),
            item: "fn beta".to_owned(),
            divergence: "BothModified",
            lines: Some(Lines::from(9..=13)),
            note: "newest note".to_owned(),
        };

        append_with_rotation(&log_path, &[old, first, newer], None).unwrap();
        append_with_rotation(&log_path, &[combined_old, combined_new], None).unwrap();

        let report = build_report(
            &ReportOptions {
                repo: dir.path(),
                log_path: None,
                since: Some("2026-12-27T00:00:00Z"),
                allow_missing: false,
                no_git: true,
            },
            dir.path(),
        )
        .unwrap();

        assert_eq!(report.total_chunks, 1);
        assert_eq!(report.resolved_chunks, 1);
        assert_eq!(report.unresolved_chunks, 0);
        assert_eq!(report.cached_chunks, 1);
        assert_eq!(report.files_decided, 1);
        assert_eq!(report.combined_items_count, 1);
        assert!(report.all_resolved);
        assert_eq!(report.decisions[0].file, "src/lib.rs");
        assert!(report.decisions[0].resolved);
        assert_eq!(report.combined_items[0].note, "newest note");
    }

    #[test]
    fn missing_log_errors_unless_allow_missing_is_set() {
        let dir = tempdir().unwrap();
        let err = build_report(
            &ReportOptions {
                repo: dir.path(),
                log_path: None,
                since: None,
                allow_missing: false,
                no_git: true,
            },
            dir.path(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("failed to read decision log"));

        let empty = build_report(
            &ReportOptions {
                repo: dir.path(),
                log_path: None,
                since: None,
                allow_missing: true,
                no_git: true,
            },
            dir.path(),
        )
        .unwrap();
        assert_eq!(empty.total_chunks, 0);
        assert!(empty.all_resolved);
        assert_eq!(
            empty.format_markdown(),
            "No conflict decisions or combined items recorded.\n"
        );
    }

    #[test]
    fn sanitizes_markdown_cells_code_spans_and_utf8_truncation() {
        let hostile = "line1\nline2 | <script>alert(1)</script> [click](https://evil.example) http://a.test @org/team";
        let sanitized = sanitize_table_cell(hostile, 240);
        assert!(!sanitized.contains('\n'));
        assert!(sanitized.contains(r"\|"));
        assert!(sanitized.contains("&lt;script&gt;"));
        assert!(sanitized.contains(r"\[click\]"));
        assert!(sanitized.contains("https&#58;//evil.example"));
        assert!(sanitized.contains("http&#58;//a.test"));
        assert!(sanitized.contains("@\u{200B}org/team"));
        assert!(!sanitized.contains("@org/team"));

        let truncated = sanitize_table_cell("aééééééé", 6);
        assert_eq!(truncated, "aéé...");

        assert_eq!(format_code_span("a`b|c", true), r"``a`b\|c``");
        assert_eq!(format_code_span("`edge`", false), "`` `edge` ``");
        assert_eq!(format_code_span("a|b", false), "`a|b`");
    }

    #[test]
    fn format_confidence_keeps_distinction_above_threshold() {
        assert_eq!(format_confidence(0.95), "0.95");
        assert_eq!(format_confidence(0.951), "0.951");
        assert_eq!(format_confidence(0.985), "0.985");
        assert_eq!(format_confidence(1.0), "1.00");
    }
}

#[cfg(kani)]
mod verification {
    use super::*;

    #[kani::proof]
    fn prove_rfc3339_utc_validator_bounded() {
        let raw: [u8; 20] = kani::any();
        if validate_rfc3339_utc_bytes(&raw).is_ok() {
            let year = parse_digits(&raw[0..4]).unwrap();
            let month = parse_digits(&raw[5..7]).unwrap();
            let day = parse_digits(&raw[8..10]).unwrap();
            let hour = parse_digits(&raw[11..13]).unwrap();
            let minute = parse_digits(&raw[14..16]).unwrap();
            let second = parse_digits(&raw[17..19]).unwrap();
            assert!(year >= 1970);
            assert!((1..=12).contains(&month));
            assert!(day >= 1 && day <= days_in_month(year, month));
            assert!(hour < 24 && minute < 60 && second < 60);
        }
    }

    #[kani::proof]
    fn prove_escape_cell_char_neutralizes_all_dangerous_ascii() {
        let byte: u8 = kani::any();
        kani::assume(byte < 128);
        let ch = char::from(byte);
        match escape_cell_char(ch) {
            Some(escaped) => {
                let bytes = escaped.as_bytes();
                assert!(bytes.len() <= 4);
                for idx in 0..4 {
                    if idx < bytes.len() {
                        let b = bytes[idx];
                        assert!(b != b'\n' && b != b'\r');
                        assert!(b != b'<' && b != b'>');
                        if b == b'|' || b == b'[' || b == b']' {
                            assert!(idx > 0 && bytes[idx - 1] == b'\\');
                        }
                        if b == b'@' {
                            assert!(
                                idx + 3 < bytes.len()
                                    && bytes[idx + 1] == 0xE2
                                    && bytes[idx + 2] == 0x80
                                    && bytes[idx + 3] == 0x8B
                            );
                        }
                    }
                }
            }
            None => {
                assert!(!matches!(ch, '|' | '<' | '>' | '[' | ']' | '@'));
            }
        }
    }

    #[kani::proof]
    fn prove_scheme_prefix_len_matches_exact_http_and_https() {
        let raw: [u8; 8] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= 8);
        let slice = &raw[..len];
        let result = scheme_prefix_len(slice);
        let is_https = len == 8 && raw.eq_ignore_ascii_case(b"https://");
        let is_http = len >= 7 && raw[..7].eq_ignore_ascii_case(b"http://");
        if let Some(prefix_len) = result {
            assert!(prefix_len + 3 <= len);
        }
        assert_eq!(result == Some(5), is_https);
        assert_eq!(result == Some(4), is_http);
    }
}
