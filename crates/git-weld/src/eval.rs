//! Empirical evaluation harness that replays historical two-parent Git merge
//! commits, derives per-chunk ground truth against each committed merge, and
//! reports auto-resolution precision, recall, false-positive rate, and
//! confidence calibration.

use crate::{
    cache::Cache,
    merge::{ConflictLabels, LineMerge, Version, Versions},
    provider::{self, MergeAction},
    semantic::{Language, SemanticMerge},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::HashSet,
    fmt::Write,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Options for [`evaluate_repo`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EvalOptions<'a> {
    pub repo: &'a Path,
    pub rev_range: Option<&'a str>,
    pub max_commits: usize,
    pub provider: &'a str,
    pub threshold: f64,
    pub timeout: Duration,
    pub no_cache: bool,
}

/// Ground-truth action distribution across evaluated chunks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ActionCounts {
    pub take_ours: usize,
    pub take_theirs: usize,
    pub manual: usize,
}

impl ActionCounts {
    fn record(&mut self, action: MergeAction) {
        match action {
            MergeAction::TakeOurs => self.take_ours += 1,
            MergeAction::TakeTheirs => self.take_theirs += 1,
            MergeAction::Manual => self.manual += 1,
        }
    }

    fn single_side_total(self) -> usize {
        self.take_ours + self.take_theirs
    }
}

/// Calibration bucket counting predictions and exact ground-truth matches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CalibrationBucket {
    pub label: String,
    pub count: usize,
    pub correct: usize,
}

/// Per-chunk evaluation record included in [`EvalReport`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChunkEvalSample {
    pub commit: String,
    pub file: String,
    pub items: Vec<String>,
    pub ground_truth: MergeAction,
    pub predicted: Option<MergeAction>,
    pub confidence: Option<f64>,
    pub auto_resolved: bool,
    pub correct: Option<bool>,
    pub cached: bool,
}

/// Aggregate empirical report produced by [`evaluate_repo`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EvalReport {
    pub provider: String,
    pub threshold: f64,
    pub commits_scanned: usize,
    pub files_evaluated: usize,
    pub chunks_evaluated: usize,
    pub ground_truth: ActionCounts,
    pub auto_resolved: usize,
    pub true_positives: usize,
    pub false_positives: usize,
    pub auto_resolve_rate: f64,
    pub precision: Option<f64>,
    pub recall_single_side: Option<f64>,
    pub false_positive_rate: f64,
    pub provider_errors: usize,
    pub total_eval_ms: u64,
    pub calibration: Vec<CalibrationBucket>,
    pub samples: Vec<ChunkEvalSample>,
}

impl EvalReport {
    /// Formats a human-readable summary table.
    pub fn format_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "git-weld eval (provider: {}, threshold: {})",
            self.provider, self.threshold
        );
        let _ = writeln!(
            out,
            "commits scanned: {}, files evaluated: {}, chunks evaluated: {}",
            self.commits_scanned, self.files_evaluated, self.chunks_evaluated
        );
        let _ = writeln!(
            out,
            "ground truth: TakeOurs={}, TakeTheirs={}, Manual={}",
            self.ground_truth.take_ours, self.ground_truth.take_theirs, self.ground_truth.manual
        );
        let precision = self.precision.map_or_else(
            || "n/a".to_owned(),
            |value| format!("{:.1}%", value * 100.0),
        );
        let recall = self.recall_single_side.map_or_else(
            || "n/a".to_owned(),
            |value| format!("{:.1}%", value * 100.0),
        );
        let _ = writeln!(
            out,
            "auto-resolved: {} ({:.1}%), TP: {}, FP: {}, precision: {}, single-side recall: {}, FPR: {:.1}%",
            self.auto_resolved,
            self.auto_resolve_rate * 100.0,
            self.true_positives,
            self.false_positives,
            precision,
            recall,
            self.false_positive_rate * 100.0
        );
        let _ = writeln!(
            out,
            "provider errors: {}, total eval time: {} ms",
            self.provider_errors, self.total_eval_ms
        );
        let _ = writeln!(out, "calibration:");
        for bucket in &self.calibration {
            let acc = if bucket.count == 0 {
                "n/a".to_owned()
            } else {
                format!(
                    "{:.1}%",
                    bucket.correct as f64 / bucket.count as f64 * 100.0
                )
            };
            let _ = writeln!(
                out,
                "  {:<13} count={:<4} correct={:<4} accuracy={acc}",
                bucket.label, bucket.count, bucket.correct
            );
        }
        out
    }
}

/// Evaluates historical two-parent merge commits in `options.repo` against the
/// configured provider and computes accuracy and calibration metrics.
pub fn evaluate_repo(options: &EvalOptions<'_>, env: provider::Env<'_>) -> Result<EvalReport> {
    ensure!(
        options.threshold > 0.0 && options.threshold <= 1.0,
        "the threshold must be more than 0 and at most 1"
    );
    let loaded =
        provider::load(options.provider, env).map_err(|error| anyhow::anyhow!("{error}"))?;
    let runtime = if loaded.is_some() {
        Some(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("cannot start a Tokio runtime for evaluation")?,
        )
    } else {
        None
    };
    let provider_name = loaded
        .as_ref()
        .map_or(provider::MANUAL, |provider| provider.name())
        .to_owned();
    let cache = loaded
        .as_ref()
        .filter(|provider| !options.no_cache && provider.cache_key().is_some())
        .and_then(|_| Cache::open_in_repo(options.repo));

    let commits = list_two_parent_merges(options.repo, options.rev_range, options.max_commits)?;
    let mut files_evaluated = 0usize;
    let mut chunks_evaluated = 0usize;
    let mut ground_truth = ActionCounts::default();
    let mut auto_resolved = 0usize;
    let mut true_positives = 0usize;
    let mut false_positives = 0usize;
    let mut provider_errors = 0usize;
    let mut total_eval_ms = 0u64;
    let mut calibration = vec![
        CalibrationBucket {
            label: "[0.0, 0.5)".to_owned(),
            count: 0,
            correct: 0,
        },
        CalibrationBucket {
            label: "[0.5, 0.8)".to_owned(),
            count: 0,
            correct: 0,
        },
        CalibrationBucket {
            label: "[0.8, 0.95]".to_owned(),
            count: 0,
            correct: 0,
        },
        CalibrationBucket {
            label: "(0.95, 1.0]".to_owned(),
            count: 0,
            correct: 0,
        },
    ];
    let mut samples = Vec::new();

    for (merge_sha, parent1, parent2) in &commits {
        let Some(base_sha) = git_stdout_trimmed(
            options.repo,
            &["merge-base", parent1.as_str(), parent2.as_str()],
        ) else {
            continue;
        };
        let files = common_changed_supported_files(options.repo, &base_sha, parent1, parent2);
        let short_sha: String = merge_sha.chars().take(7).collect();

        for file in files {
            let (Some(base), Some(ours), Some(theirs), Some(merged)) = (
                git_show_blob(options.repo, &base_sha, &file),
                git_show_blob(options.repo, parent1, &file),
                git_show_blob(options.repo, parent2, &file),
                git_show_blob(options.repo, merge_sha, &file),
            ) else {
                continue;
            };
            let versions = Versions { base, ours, theirs };
            let Ok(line_merge) = LineMerge::new(&versions) else {
                continue;
            };
            if line_merge.is_clean() {
                continue;
            }
            let semantic = SemanticMerge::analyze(Path::new(&file), &line_merge);
            let Ok(Some((asked, state))) = semantic.semantic_state() else {
                continue;
            };
            let truths = semantic.derive_chunk_ground_truth(&asked, &merged);
            if truths.iter().all(Option::is_none) {
                continue;
            }
            files_evaluated += 1;

            let evaluated = loaded
                .as_ref()
                .zip(runtime.as_ref())
                .map(|(provider, runtime)| {
                    let started = Instant::now();
                    let batch = provider::evaluate_with_cache_on_runtime(
                        provider.as_ref(),
                        &state,
                        cache.as_ref(),
                        options.timeout,
                        runtime,
                    );
                    total_eval_ms =
                        total_eval_ms.saturating_add(started.elapsed().as_millis() as u64);
                    if batch.error.is_some() {
                        provider_errors += 1;
                    }
                    batch
                });

            let mut takes: Vec<Option<Version>> = vec![None; semantic.chunks().len()];
            if let Some(batch) = evaluated.as_ref() {
                for (pos, &chunk_index) in asked.iter().enumerate() {
                    if let Some(entry) = batch.decisions.get(pos).and_then(Option::as_ref)
                        && entry.decision.is_auto_resolvable_with(options.threshold)
                    {
                        takes[chunk_index] = match entry.decision.decision {
                            MergeAction::TakeOurs => Some(Version::Ours),
                            MergeAction::TakeTheirs => Some(Version::Theirs),
                            MergeAction::Manual => None,
                        };
                    }
                }
            }
            if takes.iter().any(Option::is_some) {
                let _ = semantic.resolve_with_labels(&mut takes, 7, ConflictLabels::DEFAULT);
            }

            for (pos, truth) in truths.into_iter().enumerate() {
                let Some(truth) = truth else {
                    continue;
                };
                chunks_evaluated += 1;
                ground_truth.record(truth);
                let chunk_index = asked[pos];
                let chunk_items = semantic.chunks()[chunk_index].items.clone();

                let resolved_decision = evaluated
                    .as_ref()
                    .and_then(|batch| batch.decisions.get(pos))
                    .and_then(Option::as_ref);
                if let Some(entry) = resolved_decision {
                    let conf = entry.decision.confidence.value();
                    let is_auto = takes[chunk_index].is_some();
                    let is_correct = entry.decision.decision == truth;
                    let bucket = &mut calibration[bucket_index(conf)];
                    bucket.count += 1;
                    if is_correct {
                        bucket.correct += 1;
                    }
                    if is_auto {
                        auto_resolved += 1;
                        if is_correct {
                            true_positives += 1;
                        } else {
                            false_positives += 1;
                        }
                    }
                    samples.push(ChunkEvalSample {
                        commit: short_sha.clone(),
                        file: file.clone(),
                        items: chunk_items,
                        ground_truth: truth,
                        predicted: Some(entry.decision.decision),
                        confidence: Some(conf),
                        auto_resolved: is_auto,
                        correct: Some(is_correct),
                        cached: entry.cached,
                    });
                } else {
                    samples.push(ChunkEvalSample {
                        commit: short_sha.clone(),
                        file: file.clone(),
                        items: chunk_items,
                        ground_truth: truth,
                        predicted: None,
                        confidence: None,
                        auto_resolved: false,
                        correct: None,
                        cached: false,
                    });
                }
            }
        }
    }

    if let Some(runtime) = runtime {
        runtime.shutdown_background();
    }

    let auto_resolve_rate = ratio(auto_resolved, chunks_evaluated);
    let precision = (auto_resolved > 0).then(|| ratio(true_positives, auto_resolved));
    let single_side = ground_truth.single_side_total();
    let recall_single_side = (single_side > 0).then(|| ratio(true_positives, single_side));
    let false_positive_rate = ratio(false_positives, chunks_evaluated);

    Ok(EvalReport {
        provider: provider_name,
        threshold: options.threshold,
        commits_scanned: commits.len(),
        files_evaluated,
        chunks_evaluated,
        ground_truth,
        auto_resolved,
        true_positives,
        false_positives,
        auto_resolve_rate,
        precision,
        recall_single_side,
        false_positive_rate,
        provider_errors,
        total_eval_ms,
        calibration,
        samples,
    })
}

fn bucket_index(confidence: f64) -> usize {
    if confidence < 0.5 {
        0
    } else if confidence < 0.8 {
        1
    } else if confidence <= 0.95 {
        2
    } else {
        3
    }
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn list_two_parent_merges(
    repo: &Path,
    rev_range: Option<&str>,
    max_commits: usize,
) -> Result<Vec<(String, String, String)>> {
    let limit = max_commits.to_string();
    let target = rev_range.unwrap_or("HEAD");
    let output = git_command(repo)
        .args(["rev-list", "--merges", "--parents", "-n", &limit, target])
        .output()
        .context("failed to run git rev-list")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git rev-list failed: {}", stderr.trim());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut merges = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 3 {
            merges.push((
                parts[0].to_owned(),
                parts[1].to_owned(),
                parts[2].to_owned(),
            ));
        }
    }
    Ok(merges)
}

fn common_changed_supported_files(
    repo: &Path,
    base: &str,
    parent1: &str,
    parent2: &str,
) -> Vec<String> {
    let ours = changed_files(repo, base, parent1);
    let theirs = changed_files(repo, base, parent2);
    let mut common: Vec<String> = ours
        .intersection(&theirs)
        .filter(|path| Language::from_path(Path::new(path)).is_some())
        .cloned()
        .collect();
    common.sort();
    common
}

fn changed_files(repo: &Path, from: &str, to: &str) -> HashSet<String> {
    let Ok(output) = git_command(repo)
        .args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--name-only",
            "-z",
            from,
            to,
        ])
        .output()
    else {
        return HashSet::new();
    };
    if !output.status.success() {
        return HashSet::new();
    }
    parse_nul_delimited_paths(&output.stdout)
}

fn parse_nul_delimited_paths(bytes: &[u8]) -> HashSet<String> {
    bytes
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
        .filter_map(|entry| std::str::from_utf8(entry).ok())
        .map(str::to_owned)
        .collect()
}

fn git_show_blob(repo: &Path, rev: &str, path: &str) -> Option<Vec<u8>> {
    let spec = format!("{rev}:{path}");
    let output = git_command(repo).args(["show", &spec]).output().ok()?;
    output.status.success().then_some(output.stdout)
}

fn git_stdout_trimmed(repo: &Path, args: &[&str]) -> Option<String> {
    let output = git_command(repo).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn git_command(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(repo)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn git_ok(repo: &Path, args: &[&str]) {
        let output = git_command(repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", repo.join(".missing-gitconfig"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(repo: &Path) {
        git_ok(
            repo,
            &["init", "--quiet", "--initial-branch=main", "--template="],
        );
        git_ok(repo, &["config", "user.name", "git-weld tests"]);
        git_ok(repo, &["config", "user.email", "git-weld@example.invalid"]);
        git_ok(repo, &["config", "commit.gpgsign", "false"]);
        git_ok(repo, &["config", "core.autocrlf", "false"]);
    }

    fn commit_merge(
        repo: &Path,
        file: &str,
        base: &str,
        ours: &str,
        theirs: &str,
        merged: &str,
        branch: &str,
    ) {
        let target = repo.join(file);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&target, base).unwrap();
        git_ok(repo, &["add", "--", file]);
        git_ok(repo, &["commit", "--quiet", "-m", "base"]);

        git_ok(repo, &["checkout", "--quiet", "-b", branch]);
        fs::write(&target, theirs).unwrap();
        git_ok(repo, &["add", "--", file]);
        git_ok(repo, &["commit", "--quiet", "-m", "theirs"]);

        git_ok(repo, &["checkout", "--quiet", "main"]);
        fs::write(&target, ours).unwrap();
        git_ok(repo, &["add", "--", file]);
        git_ok(repo, &["commit", "--quiet", "-m", "ours"]);

        let _ = git_command(repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", repo.join(".missing-gitconfig"))
            .args(["merge", "--no-commit", "--no-ff", branch])
            .output()
            .unwrap();
        fs::write(&target, merged).unwrap();
        git_ok(repo, &["add", "--", file]);
        git_ok(repo, &["commit", "--quiet", "-m", "merge"]);
    }

    #[test]
    fn parse_nul_delimited_paths_preserves_special_utf8_and_skips_invalid_entries() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"src/caf\xc3\xa9.rs\0");
        raw.extend_from_slice(b"dir with spaces/\"quoted\"\\file.py\0");
        raw.extend_from_slice(b"line\nbreak\tfile.ts\0");
        raw.extend_from_slice(b"-leading-dash.go\0");
        raw.extend_from_slice(b"bad/\xff/path.rs\0");
        raw.extend_from_slice(b"\0");

        let parsed = parse_nul_delimited_paths(&raw);
        let expected: HashSet<String> = [
            "src/caf\u{00e9}.rs",
            "dir with spaces/\"quoted\"\\file.py",
            "line\nbreak\tfile.ts",
            "-leading-dash.go",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(parsed, expected);
    }

    #[test]
    fn changed_files_and_evaluate_repo_handle_non_ascii_and_spaced_filenames() {
        let dir = tempdir().unwrap();
        let repo = dir.path();
        init_repo(repo);

        let file = "src/caf\u{00e9} module/my file.rs";
        commit_merge(
            repo,
            file,
            "fn value() -> u32 {\n    0\n}\n",
            "fn value() -> u32 {\n    1\n}\n",
            "fn value() -> u32 {\n    2\n}\n",
            "fn value() -> u32 {\n    1\n}\n",
            "feature",
        );

        let base_sha = git_stdout_trimmed(repo, &["merge-base", "HEAD^1", "HEAD^2"]).unwrap();
        let changed_ours = changed_files(repo, &base_sha, "HEAD^1");
        let changed_theirs = changed_files(repo, &base_sha, "HEAD^2");
        assert!(changed_ours.contains(file), "got {changed_ours:?}");
        assert!(changed_theirs.contains(file), "got {changed_theirs:?}");

        let options = EvalOptions {
            repo,
            rev_range: None,
            max_commits: 10,
            provider: "manual",
            threshold: 0.95,
            timeout: Duration::from_secs(5),
            no_cache: true,
        };
        let report = evaluate_repo(&options, &|_| None).unwrap();
        assert_eq!(report.files_evaluated, 1);
        assert_eq!(report.chunks_evaluated, 1);
        assert_eq!(report.ground_truth.take_ours, 1);
        assert_eq!(report.samples[0].file, file);
    }

    #[test]
    fn rolled_back_chunks_are_not_counted_as_auto_resolved() {
        let dir = tempdir().unwrap();
        let repo = dir.path();
        init_repo(repo);

        let base = "\
class A:
    def f(self):
        return 1

    def g(self):
        return 2


x = 0


def other():
    return 10
";
        let ours = "\
class A:
    def f(self):
        return 10



x = 0


def other():
    return 20
";
        let theirs = "\
class A:

    def g(self):
        return 20


x = 0


def other():
    return 30
";
        let merged = "\
class A:
    def f(self):
        return 10

    def g(self):
        return 20


x = 0


def other():
    return 20
";
        commit_merge(repo, "app.py", base, ours, theirs, merged, "clash");

        let mock_decisions = concat!(
            "[",
            r#"{"decision":"TakeTheirs","confidence":0.99,"reason":"delete f"},"#,
            r#"{"decision":"TakeOurs","confidence":0.99,"reason":"delete g"},"#,
            r#"{"decision":"TakeOurs","confidence":0.99,"reason":"keep ours other"}"#,
            "]"
        );
        let options = EvalOptions {
            repo,
            rev_range: None,
            max_commits: 10,
            provider: "mock",
            threshold: 0.95,
            timeout: Duration::from_secs(5),
            no_cache: true,
        };
        let report = evaluate_repo(&options, &|key| {
            (key == "WELD_MOCK_DECISION").then(|| mock_decisions.to_owned())
        })
        .unwrap();

        assert_eq!(report.files_evaluated, 1);
        assert_eq!(report.chunks_evaluated, 3);
        assert_eq!(report.ground_truth.take_ours, 2);
        assert_eq!(report.ground_truth.take_theirs, 1);
        assert_eq!(report.auto_resolved, 1);
        assert_eq!(report.true_positives, 1);
        assert_eq!(report.false_positives, 0);
        assert_eq!(report.precision, Some(1.0));
        assert_eq!(report.false_positive_rate, 0.0);
        assert!(!report.samples[0].auto_resolved);
        assert!(!report.samples[1].auto_resolved);
        assert!(report.samples[2].auto_resolved);
        // Raw predictions remain recorded in calibration buckets.
        assert_eq!(report.calibration[3].count, 3);
        assert_eq!(report.calibration[3].correct, 1);
    }
}
