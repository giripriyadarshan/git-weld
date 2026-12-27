//! CLI subcommands (`init`, `doctor`, `cache`, `eval`) and shared argument
//! parsers used by the thin `git-weld` binary entry point.

use crate::{
    cache::{self, Cache},
    eval::{self, EvalOptions},
    merge::{LineMerge, Versions},
    provider,
    semantic::SemanticMerge,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand as ClapSubcommand};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

const DEFAULT_EXTENSIONS: [&str; 11] = [
    "rs", "py", "go", "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts",
];

#[derive(Args, Debug)]
pub struct MergeArgs {
    #[arg(
        short = 'o',
        long = "base",
        value_name = "FILE",
        allow_hyphen_values = true,
        help = "Common ancestor (%O)"
    )]
    pub base: Option<PathBuf>,
    #[arg(
        short = 'a',
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        help = "Our version and output file (%A)"
    )]
    pub ours: Option<PathBuf>,
    #[arg(
        short = 'b',
        long,
        value_name = "FILE",
        allow_hyphen_values = true,
        help = "Their version (%B)"
    )]
    pub theirs: Option<PathBuf>,
    #[arg(
        short = 'p',
        long,
        value_name = "PATH",
        allow_hyphen_values = true,
        help = "Logical working-tree path (%P)"
    )]
    pub path: Option<PathBuf>,
    #[arg(
        long,
        env = "WELD_PROVIDER",
        default_value = provider::MANUAL,
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
        help = "Decision provider: manual, gemini, jev, clef, ollama, openai, or mock"
    )]
    pub provider: String,
    #[arg(
        long,
        env = "WELD_TIMEOUT",
        value_name = "SECONDS",
        default_value = "10",
        value_parser = parse_timeout
    )]
    pub timeout: Duration,
    #[arg(long, env = "WELD_NO_CACHE", value_parser = parse_bool_env)]
    pub no_cache: bool,
    #[arg(
        short = 'l',
        long,
        value_name = "LENGTH",
        default_value_t = 7,
        value_parser = clap::value_parser!(u16).range(1..)
    )]
    pub marker_size: u16,
    #[arg(
        long,
        env = "WELD_THRESHOLD",
        default_value = "0.95",
        value_parser = parse_threshold
    )]
    pub threshold: f64,
    #[arg(long, env = "WELD_DRY_RUN", value_parser = parse_bool_env)]
    pub dry_run: bool,
    #[arg(long, default_value = "base", allow_hyphen_values = true)]
    pub base_label: String,
    #[arg(long, default_value = "HEAD", allow_hyphen_values = true)]
    pub ours_label: String,
    #[arg(long, default_value = "theirs", allow_hyphen_values = true)]
    pub theirs_label: String,
    #[arg(long, env = "WELD_LOG_PATH", value_name = "PATH")]
    pub log_path: Option<PathBuf>,
    #[arg(
        long,
        env = "WELD_LOG_MAX_BYTES",
        default_value = "10485760",
        value_parser = parse_log_max_bytes
    )]
    pub log_max_bytes: u64,
}

#[derive(ClapSubcommand, Debug)]
pub enum Subcommand {
    /// Configure the local Git repository to use git-weld
    Init(InitArgs),
    /// Check Git setup, cache health, and provider configuration
    Doctor(DoctorArgs),
    /// Inspect, prune, or clear the SQLite decision cache
    Cache(CacheArgs),
    /// Replay historical merge commits and report decision quality metrics
    Eval(EvalArgs),
}

#[derive(Args, Debug)]
pub struct InitArgs {
    /// Default provider baked into the local merge driver command
    #[arg(long)]
    pub provider: Option<String>,
    /// Default confidence threshold baked into the local merge driver command
    #[arg(long, value_parser = parse_threshold)]
    pub threshold: Option<f64>,
    /// Comma-separated file extensions for .gitattributes (e.g. rs,py,go,ts)
    #[arg(long)]
    pub extensions: Option<String>,
    /// Do not update .gitattributes
    #[arg(long)]
    pub no_gitattributes: bool,
    /// Do not add .git-weld.log entries to <git-common-dir>/info/exclude
    #[arg(long)]
    pub no_exclude: bool,
}

#[derive(Args, Debug)]
pub struct DoctorArgs {
    /// Provider to validate
    #[arg(long, env = "WELD_PROVIDER", default_value = provider::MANUAL)]
    pub provider: String,
    /// Timeout used when --live probes the provider
    #[arg(long, env = "WELD_TIMEOUT", default_value = "10", value_parser = parse_timeout)]
    pub timeout: Duration,
    /// Send a synthetic 1-chunk probe request to the configured provider
    #[arg(long)]
    pub live: bool,
}

#[derive(Args, Debug)]
pub struct CacheArgs {
    #[command(subcommand)]
    pub action: CacheCommand,
}

#[derive(ClapSubcommand, Debug)]
pub enum CacheCommand {
    /// Print decision cache statistics
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Remove expired entries from the decision cache
    Prune,
    /// Delete every entry in the decision cache
    Clear,
}

#[derive(Args, Debug)]
pub struct EvalArgs {
    /// Git repository to scan
    #[arg(long, default_value = ".")]
    pub repo: PathBuf,
    /// Optional git rev-list revision or range (defaults to HEAD)
    #[arg(long)]
    pub rev_range: Option<String>,
    /// Maximum number of merge commits to inspect
    #[arg(long, default_value_t = 50)]
    pub max_commits: usize,
    /// Provider to evaluate (or `manual` to inspect ground truth only)
    #[arg(long, env = "WELD_PROVIDER", default_value = provider::MANUAL)]
    pub provider: String,
    /// Confidence threshold for auto-resolution
    #[arg(long, env = "WELD_THRESHOLD", default_value = "0.95", value_parser = parse_threshold)]
    pub threshold: f64,
    /// Time limit per file evaluation
    #[arg(long, env = "WELD_TIMEOUT", default_value = "10", value_parser = parse_timeout)]
    pub timeout: Duration,
    /// Bypass the decision cache
    #[arg(long, env = "WELD_NO_CACHE", value_parser = parse_bool_env)]
    pub no_cache: bool,
    /// Emit JSON instead of a summary table
    #[arg(long)]
    pub json: bool,
}

/// Dispatches a CLI subcommand and returns its process exit code.
pub fn run(
    command: Subcommand,
    env: provider::Env<'_>,
    work_dir: &Path,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode> {
    match command {
        Subcommand::Init(args) => run_init(&args, work_dir, stdout),
        Subcommand::Doctor(args) => run_doctor(&args, env, work_dir, stdout, stderr),
        Subcommand::Cache(args) => run_cache(&args, work_dir, stdout),
        Subcommand::Eval(args) => run_eval(&args, env, work_dir, stdout),
    }
}

pub fn parse_timeout(value: &str) -> Result<Duration, String> {
    let seconds: f64 = value
        .trim()
        .parse()
        .map_err(|_| format!("`{value}` is not a number of seconds"))?;
    validate_timeout_seconds(seconds).map_err(str::to_owned)
}

fn validate_timeout_seconds(seconds: f64) -> Result<Duration, &'static str> {
    if !(seconds > 0.0 && seconds <= 3600.0) {
        return Err("the timeout must be more than 0 and at most 3600 seconds");
    }
    let duration = Duration::from_secs_f64(seconds);
    if duration.is_zero() {
        return Err("the timeout must be more than 0 and at most 3600 seconds");
    }
    Ok(duration)
}

pub fn parse_threshold(value: &str) -> Result<f64, String> {
    let threshold: f64 = value
        .trim()
        .parse()
        .map_err(|_| format!("`{value}` is not a valid threshold"))?;
    validate_threshold_value(threshold).map_err(str::to_owned)
}

fn validate_threshold_value(threshold: f64) -> Result<f64, &'static str> {
    if !(threshold > 0.0 && threshold <= 1.0) {
        return Err("the threshold must be more than 0 and at most 1");
    }
    Ok(threshold)
}

pub fn parse_bool_env(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" | "off" => Ok(false),
        "1" | "true" | "yes" | "on" => Ok(true),
        _ => Err(format!("`{value}` is not a valid boolean")),
    }
}

pub fn parse_log_max_bytes(value: &str) -> Result<u64, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(crate::DEFAULT_LOG_MAX_BYTES);
    }
    trimmed
        .parse()
        .map_err(|_| format!("`{value}` is not a valid byte count"))
}

fn run_init(args: &InitArgs, work_dir: &Path, stdout: &mut dyn Write) -> Result<ExitCode> {
    let top_level = git_stdout(work_dir, &["rev-parse", "--show-toplevel"])
        .context("git-weld init must be run inside a Git repository")?;
    let repo_root = PathBuf::from(top_level);
    let common_dir_raw = git_stdout(work_dir, &["rev-parse", "--git-common-dir"])
        .context("cannot locate shared Git directory")?;
    let common_dir = work_dir.join(common_dir_raw);

    let mut driver = String::from(
        "git-weld -o %O -a %A -b %B -p %P -l %L --base-label %S --ours-label %X --theirs-label %Y",
    );
    if let Some(name) = &args.provider {
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
            "provider name `{name}` contains invalid characters"
        );
        driver.push_str(&format!(" --provider {name}"));
    }
    if let Some(threshold) = args.threshold {
        driver.push_str(&format!(" --threshold {threshold}"));
    }

    run_git(
        &repo_root,
        &[
            "config",
            "--local",
            "merge.git-weld.name",
            "git-weld Semantic Merge Driver",
        ],
    )?;
    run_git(
        &repo_root,
        &["config", "--local", "merge.git-weld.driver", &driver],
    )?;
    run_git(
        &repo_root,
        &["config", "--local", "merge.git-weld.recursive", "binary"],
    )?;
    let _ = writeln!(stdout, "configured local merge.git-weld driver");

    if !args.no_gitattributes {
        let extensions = parse_extensions(args.extensions.as_deref())?;
        let attr_path = repo_root.join(".gitattributes");
        let entries: Vec<String> = extensions
            .into_iter()
            .map(|ext| format!("*.{ext} merge=git-weld"))
            .collect();
        let added = ensure_lines(&attr_path, &entries)?;
        let _ = writeln!(stdout, "updated {} ({added} added)", attr_path.display());
    }

    if !args.no_exclude {
        let exclude_path = common_dir.join("info/exclude");
        let added = ensure_lines(
            &exclude_path,
            &[".git-weld.log".to_owned(), ".git-weld.log.1".to_owned()],
        )?;
        let _ = writeln!(stdout, "updated {} ({added} added)", exclude_path.display());
    }

    Ok(ExitCode::SUCCESS)
}

fn parse_extensions(raw: Option<&str>) -> Result<Vec<String>> {
    match raw {
        None => Ok(DEFAULT_EXTENSIONS
            .iter()
            .map(|ext| (*ext).to_owned())
            .collect()),
        Some(list) => {
            let mut exts = Vec::new();
            for item in list.split(',') {
                let ext = item.trim().trim_start_matches('.');
                if ext.is_empty() {
                    continue;
                }
                ensure!(
                    ext.bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
                    "invalid extension `{ext}`"
                );
                exts.push(ext.to_owned());
            }
            ensure!(!exts.is_empty(), "no valid file extensions provided");
            Ok(exts)
        }
    }
}

fn ensure_lines(path: &Path, desired: &[String]) -> Result<usize> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = existing.lines().map(str::to_owned).collect();
    let mut added = 0usize;
    for entry in desired {
        if !lines.iter().any(|line| line.trim() == entry.as_str()) {
            lines.push(entry.clone());
            added += 1;
        }
    }
    if added > 0 || !path.exists() {
        let mut content = lines.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        fs::write(path, content)?;
    }
    Ok(added)
}

fn run_doctor(
    args: &DoctorArgs,
    env: provider::Env<'_>,
    work_dir: &Path,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<ExitCode> {
    let mut ok = true;

    match git_stdout(work_dir, &["--version"]) {
        Some(version) => {
            let _ = writeln!(stdout, "[ok] git: {version}");
        }
        None => {
            ok = false;
            let _ = writeln!(stderr, "[fail] git: not found on PATH");
        }
    }

    let top_level = git_stdout(work_dir, &["rev-parse", "--show-toplevel"]);
    match &top_level {
        Some(root) => {
            let _ = writeln!(stdout, "[ok] repository: {root}");
        }
        None => {
            let _ = writeln!(stdout, "[warn] repository: not inside a Git repository");
        }
    }

    if let Some(root) = &top_level {
        let repo_root = Path::new(root);
        match git_stdout(repo_root, &["config", "--get", "merge.git-weld.driver"]) {
            Some(driver) => {
                let _ = writeln!(stdout, "[ok] merge driver: {driver}");
            }
            None => {
                let _ = writeln!(
                    stdout,
                    "[warn] merge driver: not configured (run `git-weld init`)"
                );
            }
        }
        let attrs = fs::read_to_string(repo_root.join(".gitattributes")).unwrap_or_default();
        if attrs.contains("merge=git-weld") {
            let _ = writeln!(stdout, "[ok] .gitattributes: merge=git-weld entry present");
        } else {
            let _ = writeln!(
                stdout,
                "[warn] .gitattributes: no merge=git-weld entry found"
            );
        }
        match cache::locate(repo_root) {
            Some(path) => match Cache::open(&path) {
                Some(cache) => match cache.stats(&path) {
                    Some(stats) => {
                        let _ = writeln!(
                            stdout,
                            "[ok] cache: {} ({} active, {} expired, {} bytes)",
                            stats.path.display(),
                            stats.active_entries,
                            stats.expired_entries,
                            stats.size_bytes
                        );
                    }
                    None => {
                        ok = false;
                        let _ = writeln!(stderr, "[fail] cache: cannot inspect {}", path.display());
                    }
                },
                None => {
                    ok = false;
                    let _ = writeln!(stderr, "[fail] cache: cannot open {}", path.display());
                }
            },
            None => {
                let _ = writeln!(stdout, "[warn] cache: cannot resolve git-common-dir");
            }
        }
    }

    match provider::load(&args.provider, env) {
        Ok(None) => {
            let _ = writeln!(stdout, "[ok] provider: manual (no model configured)");
        }
        Ok(Some(loaded)) => {
            let _ = writeln!(stdout, "[ok] provider: {} configured", loaded.name());
            if args.live {
                match live_probe(loaded.as_ref(), args.timeout) {
                    Ok(summary) => {
                        let _ = writeln!(stdout, "[ok] live probe: {summary}");
                    }
                    Err(error) => {
                        ok = false;
                        let _ = writeln!(stderr, "[fail] live probe: {error}");
                    }
                }
            }
        }
        Err(error) => {
            ok = false;
            let _ = writeln!(stderr, "[fail] provider: {error}");
        }
    }

    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn live_probe(loaded: &dyn provider::SystemOneProvider, timeout: Duration) -> Result<String> {
    let base = "fn probe() -> u32 {\n    1\n}\n";
    let versions = Versions {
        base: base.as_bytes().to_vec(),
        ours: base.replace("1\n", "2\n").into_bytes(),
        theirs: base.replace("1\n", "3\n").into_bytes(),
    };
    let merge = LineMerge::new(&versions).context("failed to construct probe merge")?;
    let semantic = SemanticMerge::analyze(Path::new("probe.rs"), &merge);
    let (_, state) = semantic
        .semantic_state()
        .context("failed to build probe state")?
        .context("probe produced no decidable chunk")?;
    let batch = provider::evaluate_with_cache(loaded, &state, None, timeout);
    if let Some(error) = batch.error {
        bail!("{error}");
    }
    let decision = batch
        .decisions
        .into_iter()
        .next()
        .flatten()
        .context("probe returned no decision")?;
    Ok(format!(
        "{}, confidence {}",
        decision.decision.decision, decision.decision.confidence
    ))
}

fn run_cache(args: &CacheArgs, work_dir: &Path, stdout: &mut dyn Write) -> Result<ExitCode> {
    let path = cache::locate(work_dir)
        .context("decision cache is only available inside a Git repository")?;
    let cache = Cache::open(&path)
        .with_context(|| format!("failed to open decision cache at {}", path.display()))?;
    match args.action {
        CacheCommand::Stats { json } => {
            let stats = cache
                .stats(&path)
                .context("failed to read decision cache statistics")?;
            if json {
                let _ = writeln!(stdout, "{}", serde_json::to_string_pretty(&stats)?);
            } else {
                let _ = writeln!(stdout, "cache path: {}", stats.path.display());
                let _ = writeln!(stdout, "total entries: {}", stats.total_entries);
                let _ = writeln!(stdout, "active entries: {}", stats.active_entries);
                let _ = writeln!(stdout, "expired entries: {}", stats.expired_entries);
                let _ = writeln!(stdout, "size bytes: {}", stats.size_bytes);
                let _ = writeln!(stdout, "ttl seconds: {}", stats.ttl_seconds);
            }
        }
        CacheCommand::Prune => {
            let removed = cache.prune().context("failed to prune decision cache")?;
            let _ = writeln!(stdout, "pruned {removed} expired entries");
        }
        CacheCommand::Clear => {
            let removed = cache.clear().context("failed to clear decision cache")?;
            let _ = writeln!(stdout, "cleared {removed} entries");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn run_eval(
    args: &EvalArgs,
    env: provider::Env<'_>,
    work_dir: &Path,
    stdout: &mut dyn Write,
) -> Result<ExitCode> {
    let repo = if args.repo.is_absolute() {
        args.repo.clone()
    } else {
        work_dir.join(&args.repo)
    };
    let options = EvalOptions {
        repo: &repo,
        rev_range: args.rev_range.as_deref(),
        max_commits: args.max_commits,
        provider: &args.provider,
        threshold: args.threshold,
        timeout: args.timeout,
        no_cache: args.no_cache,
    };
    let report = eval::evaluate_repo(&options, env)?;
    if args.json {
        let _ = writeln!(stdout, "{}", serde_json::to_string_pretty(&report)?);
    } else {
        let _ = write!(stdout, "{}", report.format_table());
    }
    Ok(ExitCode::SUCCESS)
}

fn git_stdout(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run git {}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_timeout_rejects_zero_subnanosecond_and_non_finite_values() {
        assert!(parse_timeout("1e-12").is_err());
        assert!(parse_timeout("0").is_err());
        assert!(parse_timeout("NaN").is_err());
        assert_eq!(parse_timeout("0.001"), Ok(Duration::from_millis(1)));
    }
}

#[cfg(kani)]
mod verification {
    use super::*;

    #[kani::proof]
    fn prove_timeout_and_threshold_validation_never_panics() {
        let value: f64 = kani::any();
        match validate_timeout_seconds(value) {
            Ok(duration) => {
                assert!(value.is_finite() && value > 0.0 && value <= 3600.0);
                assert!(!duration.is_zero() && duration <= Duration::from_secs(3600));
            }
            Err(_) => {
                assert!(
                    !(value > 0.0 && value <= 3600.0) || Duration::from_secs_f64(value).is_zero()
                );
            }
        }
        match validate_threshold_value(value) {
            Ok(threshold) => {
                assert!(value.is_finite() && value > 0.0 && value <= 1.0);
                assert!(threshold == value);
            }
            Err(_) => {
                assert!(!(value > 0.0 && value <= 1.0));
            }
        }
    }
}
