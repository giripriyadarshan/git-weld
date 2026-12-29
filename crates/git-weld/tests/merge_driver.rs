mod support;

use git_weld::{DriverOptions, MergeOutcome, provider, run_driver};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};
use support::{Response, Server};
use tempfile::{TempDir, tempdir};

// Settings that would let the caller's environment leak into a test.
const SETTINGS: [&str; 24] = [
    "WELD_PROVIDER",
    "WELD_TIMEOUT",
    "WELD_NO_CACHE",
    "WELD_THRESHOLD",
    "WELD_DRY_RUN",
    "WELD_LOG_PATH",
    "WELD_LOG_MAX_BYTES",
    "WELD_MOCK_DECISION",
    "TYPESAFE_API_KEY",
    "TYPESAFE_BASE_URL",
    "TYPESAFE_DEFAULT_MODEL",
    "OLLAMA_MODEL",
    "OLLAMA_HOST",
    "OLLAMA_API_KEY",
    "GEMINI_API_KEY",
    "GEMINI_BASE_URL",
    "GEMINI_DECISION_MODEL",
    "CLOUDFLARE_API_TOKEN",
    "CLOUDFLARE_ACCOUNT_ID",
    "CLOUDFLARE_BASE_URL",
    "CLOUDFLARE_CLEF_MODEL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENAI_MODEL",
];

const RUST_BASE: &str = "fn alpha() -> u32 {\n    1\n}\n\nfn beta() -> u32 {\n    2\n}\n";
const THREE: &str = "\
fn alpha() -> u32 {
    1
}

fn beta() -> u32 {
    2
}

fn gamma() -> u32 {
    3
}
";

struct MergeFixture {
    directory: TempDir,
}

impl MergeFixture {
    fn new() -> Self {
        Self::with_contents("base\n", "ours\n", "theirs\n")
    }

    fn with_contents(base: &str, ours: &str, theirs: &str) -> Self {
        let fixture = Self {
            directory: tempdir().unwrap(),
        };
        fs::write(fixture.path("base"), base).unwrap();
        fs::write(fixture.path("ours"), ours).unwrap();
        fs::write(fixture.path("theirs"), theirs).unwrap();
        fixture
    }

    // `fn alpha` conflicts; with `both`, `fn beta` does too.
    fn rust_conflict(both: bool) -> Self {
        let (ours, theirs) = rust_versions(both);
        Self::with_contents(RUST_BASE, &ours, &theirs)
    }

    fn three_conflicts() -> Self {
        let edit = |suffix: &str| {
            THREE
                .replace("    1\n", &format!("    1{suffix}\n"))
                .replace("    2\n", &format!("    2{suffix}\n"))
                .replace("    3\n", &format!("    3{suffix}\n"))
        };
        Self::with_contents(THREE, &edit("0"), &edit("1"))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn command(&self) -> Command {
        self.command_for("source file.rs")
    }

    // Runs in the fixture directory, where the driver writes `.git-weld.log`.
    fn command_for(&self, logical_path: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_git-weld"));
        for setting in SETTINGS {
            command.env_remove(setting);
        }
        command
            .current_dir(self.directory.path())
            .arg("-o")
            .arg(self.path("base"))
            .arg("-a")
            .arg(self.path("ours"))
            .arg("-b")
            .arg(self.path("theirs"))
            .args(["-p", logical_path]);
        command
    }

    fn mock_command(&self, decision: &str) -> Command {
        self.mock_command_for("src/lib.rs", decision)
    }

    fn mock_command_for(&self, logical_path: &str, decision: &str) -> Command {
        let mut command = self.command_for(logical_path);
        command
            .args(["--provider", "mock"])
            .env("WELD_MOCK_DECISION", decision);
        command
    }

    fn jev_command_for(&self, logical_path: &str, url: &str) -> Command {
        let mut command = self.command_for(logical_path);
        command
            .args(["--provider", "jev"])
            .env("TYPESAFE_API_KEY", "ts-test-key")
            .env("TYPESAFE_BASE_URL", url)
            .env("TYPESAFE_DEFAULT_MODEL", "jev-1.13.0");
        command
    }

    fn run_in_process(
        &self,
        logical_path: &str,
        provider_name: &str,
        no_cache: bool,
        env_pairs: &[(&str, &str)],
    ) -> (anyhow::Result<MergeOutcome>, String) {
        let base = self.path("base");
        let ours = self.path("ours");
        let theirs = self.path("theirs");
        let mut options = DriverOptions::new(&base, &ours, &theirs, Path::new(logical_path));
        options.provider = provider_name;
        options.no_cache = no_cache;
        let values: HashMap<String, String> = env_pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        let env = |key: &str| values.get(key).cloned();
        let mut diagnostics = Vec::new();
        let outcome = run_driver(&options, &env, self.directory.path(), &mut diagnostics);
        (outcome, String::from_utf8(diagnostics).unwrap())
    }

    fn result(&self) -> String {
        fs::read_to_string(self.path("ours")).unwrap()
    }

    fn log(&self) -> Vec<Value> {
        read_log(self.directory.path())
    }
}

fn rust_versions(both: bool) -> (String, String) {
    let mut ours = RUST_BASE.replace("    1\n", "    10\n");
    let mut theirs = RUST_BASE.replace("    1\n", "    100\n");
    if both {
        ours = ours.replace("    2\n", "    20\n");
        theirs = theirs.replace("    2\n", "    200\n");
    }
    (ours, theirs)
}

fn read_log(directory: &Path) -> Vec<Value> {
    match fs::read_to_string(directory.join(".git-weld.log")) {
        Ok(text) => text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn conflict(marker: usize, ours: &str, base: &str, theirs: &str) -> String {
    let markers = |character: char| character.to_string().repeat(marker);
    format!(
        "{} HEAD\n{ours}{} base\n{base}{}\n{theirs}{} theirs\n",
        markers('<'),
        markers('|'),
        markers('='),
        markers('>')
    )
}

// What the line merge writes for `MergeFixture::rust_conflict`.
fn rust_conflict_result(both: bool) -> String {
    let beta = if both {
        format!(
            "fn beta() -> u32 {{\n{}}}\n",
            conflict(7, "    20\n", "    2\n", "    200\n")
        )
    } else {
        "fn beta() -> u32 {\n    2\n}\n".to_owned()
    };
    format!(
        "fn alpha() -> u32 {{\n{}}}\n\n{beta}",
        conflict(7, "    10\n", "    1\n", "    100\n")
    )
}

fn exit(output: Output) -> (Option<i32>, String) {
    assert!(output.stdout.is_empty(), "{output:?}");
    (
        output.status.code(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn decision(action: &str, confidence: f64, reason: &str) -> String {
    json!({"decision": action, "confidence": confidence, "reason": reason}).to_string()
}

fn jev_answers(choices: &[(&str, f64)]) -> String {
    let answers: serde_json::Map<String, Value> = choices
        .iter()
        .enumerate()
        .map(|(index, (choice, confidence))| {
            (
                format!("chunk_{index}"),
                json!({
                    "type": "choice",
                    "choice": choice,
                    "confidence": confidence,
                    "probabilities": {"Manual": 0.01, "TakeOurs": 0.99, "TakeTheirs": 0.0},
                }),
            )
        })
        .collect();
    json!({
        "model": "jev-1.13.0",
        "answers": answers,
        "usage": {"input_tokens": 512, "output_tokens": 34},
    })
    .to_string()
}

#[test]
fn cli_writes_line_level_conflicts_when_no_model_is_configured() {
    let fixture = MergeFixture::rust_conflict(true);

    let (code, diagnostics) = exit(fixture.command_for("src/lib.rs").output().unwrap());

    assert_eq!(code, Some(1));
    assert_eq!(
        diagnostics,
        "git-weld: src/lib.rs: 2 conflicts in 2 chunks (provider: manual):\n\
         git-weld:   chunk 1: fn alpha\n\
         git-weld:   chunk 2: fn beta\n\
         git-weld: 2 chunks left for manual resolution, at lines 1-9 and 11-19\n"
    );
    assert_eq!(fixture.result(), rust_conflict_result(true));
    assert!(fixture.log().is_empty());
}

#[test]
fn cli_merges_edits_that_do_not_overlap_without_a_model() {
    let base = "import os\n\n\ndef alpha():\n    return 1\n\n\ndef beta():\n    return 2\n";
    let ours = base.replace("return 1", "return 10");
    let theirs = base
        .replace("import os\n", "import os\nimport sys\n")
        .replace("return 2", "return 20");
    let fixture = MergeFixture::with_contents(base, &ours, &theirs);

    let (code, diagnostics) = exit(fixture.command_for("app.py").output().unwrap());

    assert_eq!(code, Some(0));
    assert_eq!(diagnostics, "");
    assert_eq!(
        fixture.result(),
        "import os\nimport sys\n\n\ndef alpha():\n    return 10\n\n\ndef beta():\n    return 20\n"
    );
}

#[test]
fn clean_merges_need_neither_a_supported_language_nor_valid_syntax() {
    for (path, base, ours, theirs, merged) in [
        (
            "notes.txt",
            "one\ntwo\nthree\n",
            "ONE\ntwo\nthree\n",
            "one\ntwo\nTHREE\n",
            "ONE\ntwo\nTHREE\n",
        ),
        (
            "lib.rs",
            "fn a() {}\n\nfn b() {}\n",
            "fn a( {}\n\nfn b() {}\n",
            "fn a() {}\n\nfn b() { 1 }\n",
            "fn a( {}\n\nfn b() { 1 }\n",
        ),
    ] {
        let fixture = MergeFixture::with_contents(base, ours, theirs);

        let (code, diagnostics) = exit(fixture.command_for(path).output().unwrap());

        assert_eq!((code, diagnostics.as_str()), (Some(0), ""), "{path}");
        assert_eq!(fixture.result(), merged);
    }
}

#[test]
fn cli_notes_items_whose_edits_on_both_sides_were_combined() {
    let base =
        "fn alpha() -> u32 {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    a + b + c\n}\n";
    let ours = base.replace("= 1", "= 10");
    let theirs = base.replace("= 3", "= 30");
    let fixture = MergeFixture::with_contents(base, &ours, &theirs);

    let (code, diagnostics) = exit(fixture.command_for("src/lib.rs").output().unwrap());

    assert_eq!(code, Some(0));
    assert_eq!(
        diagnostics,
        "git-weld: note: both sides changed fn alpha, but the edits do not overlap, \
         so they were merged line by line\n"
    );
    assert_eq!(
        fixture.result(),
        base.replace("= 1", "= 10").replace("= 3", "= 30")
    );
}

#[test]
fn clean_merges_over_size_limit_skip_semantic_analysis() {
    let padding = format!("\n// {}\n", "x".repeat(512 * 1024));
    let base = format!(
        "fn alpha() -> u32 {{\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    a + b + c\n}}\n{padding}"
    );
    let ours = base.replace("= 1", "= 10");
    let theirs = base.replace("= 3", "= 30");
    let fixture = MergeFixture::with_contents(&base, &ours, &theirs);

    let (code, diagnostics) = exit(fixture.command_for("src/lib.rs").output().unwrap());

    assert_eq!(code, Some(0));
    assert_eq!(diagnostics, "");
    assert_eq!(
        fixture.result(),
        base.replace("= 1", "= 10").replace("= 3", "= 30")
    );
}

#[test]
fn the_line_merge_matches_git_merge_file() {
    let with_use = |text: &str| format!("use std::fmt;\n\n{text}");
    let cases: Vec<(&str, [String; 3], u16)> = vec![
        (
            "lib.rs",
            [
                with_use(THREE),
                with_use(THREE)
                    .replace("use std::fmt;\n", "use std::fmt;\nuse std::io;\n")
                    .replace("    1\n", "    10\n"),
                format!("{}\nfn delta() -> u32 {{\n    4\n}}\n", with_use(THREE))
                    .replace("    1\n", "    11\n")
                    .replace("    3\n", "    33\n"),
            ],
            7,
        ),
        (
            "app.py",
            [
                "import os\n\n\ndef alpha():\n    return 1\n".to_owned(),
                "import os\nimport sys\n\n\ndef alpha():\n    return 1\n".to_owned(),
                "import os\n\n\ndef alpha():\n    return 2\n".to_owned(),
            ],
            7,
        ),
        (
            "crlf.rs",
            [
                "a\r\nb\r\nc\r\n".to_owned(),
                "a\r\nB1\r\nc\r\n".to_owned(),
                "a\r\nB2\r\nc\r\nd\r\n".to_owned(),
            ],
            7,
        ),
        (
            "unterminated.rs",
            [
                "x\nm\ny".to_owned(),
                "x\nm\ny1".to_owned(),
                "x2\nm\ny".to_owned(),
            ],
            7,
        ),
        (
            "unterminated.rs",
            ["x\ny".to_owned(), "x\ny1".to_owned(), "x\ny2".to_owned()],
            3,
        ),
        (
            "deleted.rs",
            [
                RUST_BASE.to_owned(),
                RUST_BASE
                    .replace("fn beta() -> u32 {\n    2\n}\n", "")
                    .trim_end()
                    .to_owned()
                    + "\n",
                RUST_BASE.replace("    1\n", "    100\n"),
            ],
            11,
        ),
    ];

    for (path, [base, ours, theirs], marker_size) in cases {
        let fixture = MergeFixture::with_contents(&base, &ours, &theirs);
        let expected = git_command(
            fixture.directory.path(),
            &[
                "merge-file",
                "-p",
                "--diff3",
                "-L",
                "HEAD",
                "-L",
                "base",
                "-L",
                "theirs",
                &format!("--marker-size={marker_size}"),
                "ours",
                "base",
                "theirs",
            ],
        )
        .output()
        .unwrap();

        let output = fixture
            .command_for(path)
            .args(["-l", &marker_size.to_string()])
            .output()
            .unwrap();

        assert_eq!(
            fs::read(fixture.path("ours")).unwrap(),
            expected.stdout,
            "{path}: {}",
            String::from_utf8_lossy(&expected.stdout)
        );
        assert_eq!(
            output.status.code() == Some(0),
            expected.status.code() == Some(0),
            "{path}: {output:?}"
        );
    }
}

#[test]
fn analysis_failures_still_fall_back_to_manual_resolution() {
    for (logical_path, base, ours, theirs, reason) in [
        (
            "notes.txt",
            "a\n",
            "b\n",
            "c\n",
            "unsupported file type (supported: .rs, .py, .go, .js, .jsx, .mjs, .cjs, .ts, .tsx, .mts, .cts)",
        ),
        (
            "app.py",
            "x = 1\n",
            "x = 2\n",
            "x = (\n",
            "theirs has a syntax error at line ",
        ),
        (
            "lib.rs",
            "fn a() {}\n",
            "fn a( {}\n",
            "fn b() {}\n",
            "ours has a syntax error at line 1",
        ),
    ] {
        let fixture = MergeFixture::with_contents(base, ours, theirs);

        let (code, diagnostics) = exit(fixture.command_for(logical_path).output().unwrap());

        assert_eq!(code, Some(1), "{logical_path}");
        assert!(
            diagnostics.contains(&format!("git-weld: semantic analysis skipped: {reason}")),
            "{diagnostics}"
        );
        assert!(
            diagnostics
                .ends_with("git-weld: 1 conflict left for manual resolution, at lines 1-7\n"),
            "{diagnostics}"
        );
        assert_eq!(fixture.result(), conflict(7, ours, base, theirs));
    }

    let fixture = MergeFixture::with_contents("fn a() {}\n", "fn a() { 1 }\n", "fn a() {}\n");
    fs::write(fixture.path("theirs"), b"fn a() { \"\xff\" }\n").unwrap();
    let (code, diagnostics) = exit(fixture.command_for("lib.rs").output().unwrap());
    assert_eq!(code, Some(1));
    assert!(diagnostics.contains("git-weld: semantic analysis skipped: theirs is not valid UTF-8"));
}

#[test]
fn accepts_paths_that_start_with_a_hyphen() {
    let directory = tempdir().unwrap();
    for (name, content) in [
        ("-base", "base\n"),
        ("-ours", "ours\n"),
        ("-theirs", "theirs\n"),
    ] {
        fs::write(directory.path().join(name), content).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_git-weld"))
        .current_dir(directory.path())
        .env_remove("WELD_PROVIDER")
        .args(["-o", "-base", "-a", "-ours", "-b", "-theirs"])
        .args(["-p", "-source.rs"])
        .output()
        .unwrap();

    let (code, diagnostics) = exit(output);
    assert_eq!(code, Some(1));
    assert!(diagnostics.starts_with("git-weld: -source.rs: 1 conflict (provider: manual)\n"));
    assert_eq!(
        fs::read(directory.path().join("-ours")).unwrap(),
        b"<<<<<<< HEAD\nours\n||||||| base\nbase\n=======\ntheirs\n>>>>>>> theirs\n"
    );
}

#[test]
fn provider_flag_overrides_environment_configuration() {
    for (environment, flag, expected) in [
        ("jev", None, "jev"),
        ("jev", Some("clef"), "clef"),
        ("clef", Some("mock"), "mock"),
    ] {
        let fixture = MergeFixture::rust_conflict(false);
        let mut command = fixture.command_for("src/lib.rs");
        command
            .env("WELD_PROVIDER", environment)
            .env("WELD_MOCK_DECISION", decision("Manual", 1.0, ""));
        if let Some(provider) = flag {
            command.args(["--provider", provider]);
        }

        let (code, diagnostics) = exit(command.output().unwrap());

        assert_eq!(code, Some(1));
        assert!(
            diagnostics.starts_with(&format!(
                "git-weld: src/lib.rs: 1 conflict in 1 chunk (provider: {expected}):\n"
            )),
            "{diagnostics}"
        );
        assert_eq!(
            diagnostics.contains("git-weld: mock decided 1 chunk:"),
            expected == "mock",
            "{diagnostics}"
        );
        assert_eq!(fixture.result(), rust_conflict_result(false));
    }
}

#[test]
fn mock_provider_resolves_confident_chunks() {
    let fixture = MergeFixture::rust_conflict(false);

    let (code, diagnostics) = exit(
        fixture
            .mock_command(&decision("TakeTheirs", 0.99, "theirs\nsupersedes ours"))
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(0));
    assert_eq!(
        diagnostics,
        "git-weld: src/lib.rs: 1 conflict in 1 chunk (provider: mock):\n\
         git-weld:   chunk 1: fn alpha\n\
         git-weld: mock decided 1 chunk:\n\
         git-weld:   chunk 1: TakeTheirs, confidence 0.99, above the 0.95 threshold: \
         theirs supersedes ours\n\
         git-weld: resolved the only chunk; no conflict markers are left\n"
    );
    assert_eq!(fixture.result(), rust_versions(false).1);
    let log = fixture.log();
    assert_eq!(log.len(), 1);
    let time = log[0]["time"].as_str().unwrap();
    assert!(time.ends_with('Z') && time.len() == 20, "{time}");
    assert_eq!(
        log[0],
        json!({
            "time": time,
            "file": "src/lib.rs",
            "chunk": 1,
            "items": ["fn alpha"],
            "lines": {"start": 1, "end": 3},
            "provider": "mock",
            "decision": "TakeTheirs",
            "confidence": 0.99,
            "reason": "theirs\nsupersedes ours",
            "resolved": true,
            "cached": false,
        })
    );
}

#[test]
fn mock_provider_leaves_low_confidence_and_manual_chunks_alone() {
    let fixture = MergeFixture::rust_conflict(true);

    let (code, diagnostics) = exit(
        fixture
            .mock_command(&format!(
                "[{}, {}]",
                decision("TakeOurs", 0.95, "ours is newer"),
                decision("Manual", 0.8, "both changes matter")
            ))
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(1));
    assert!(
        diagnostics.ends_with(
            "git-weld: mock decided 2 chunks:\n\
             git-weld:   chunk 1: TakeOurs, confidence 0.95, not above the 0.95 threshold: \
             ours is newer\n\
             git-weld:   chunk 2: Manual, confidence 0.8: both changes matter\n\
             git-weld: 2 chunks left for manual resolution, at lines 1-9 and 11-19\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(fixture.result(), rust_conflict_result(true));
    let resolved: Vec<_> = fixture
        .log()
        .iter()
        .map(|record| record["resolved"].clone())
        .collect();
    assert_eq!(resolved, [json!(false), json!(false)]);
}

#[test]
fn invalid_provider_answers_fall_back_to_manual_resolution() {
    for (answer, error) in [
        (
            decision("TakeBoth", 0.99, ""),
            "unknown variant `TakeBoth`, expected one of `TakeOurs`, `TakeTheirs`, `Manual`",
        ),
        (
            decision("TakeOurs", 1.5, ""),
            "confidence 1.5 is not between 0 and 1",
        ),
        (
            r#"{"decision": "TakeOurs", "confidence": 0.99}"#.to_owned(),
            "missing field `reason`",
        ),
        (
            format!("[{}, {{}}]", decision("TakeOurs", 0.99, "")),
            "WELD_MOCK_DECISION: decision count 2 does not match chunk count 1",
        ),
    ] {
        let fixture = MergeFixture::rust_conflict(false);

        let (code, diagnostics) = exit(fixture.mock_command(&answer).output().unwrap());

        assert_eq!(code, Some(1));
        assert!(
            diagnostics.ends_with(&format!(
                "git-weld:   chunk 1: fn alpha\n\
                 git-weld: mock evaluation failed: invalid response: {error}\n\
                 git-weld: 1 chunk left for manual resolution, at lines 1-9\n"
            )),
            "{diagnostics}"
        );
        assert_eq!(fixture.result(), rust_conflict_result(false));
        assert!(fixture.log().is_empty());
    }
}

#[test]
fn unknown_or_unconfigured_providers_fall_back_to_manual_resolution() {
    for (provider, message) in [
        (
            "unknown-provider",
            "unknown provider `unknown-provider` (available: clef, gemini, jev, manual, mock, ollama, openai)",
        ),
        (
            "clef",
            "provider clef is unavailable: CLOUDFLARE_API_TOKEN is not set",
        ),
        (
            "gemini",
            "provider gemini is unavailable: GEMINI_API_KEY is not set",
        ),
        (
            "jev",
            "provider jev is unavailable: TYPESAFE_API_KEY is not set",
        ),
        (
            "mock",
            "provider mock is unavailable: WELD_MOCK_DECISION is not set",
        ),
        (
            "ollama",
            "provider ollama is unavailable: OLLAMA_MODEL is not set",
        ),
        (
            "openai",
            "provider openai is unavailable: OPENAI_API_KEY is not set",
        ),
    ] {
        let fixture = MergeFixture::rust_conflict(false);

        let output = fixture
            .command_for("src/lib.rs")
            .args(["--provider", provider])
            .output()
            .unwrap();

        let (code, diagnostics) = exit(output);
        assert_eq!(code, Some(1));
        assert!(
            diagnostics.ends_with(&format!(
                "git-weld: {message}; no model will be consulted\n\
                 git-weld: 1 chunk left for manual resolution, at lines 1-9\n"
            )),
            "{diagnostics}"
        );
        assert_eq!(fixture.result(), rust_conflict_result(false));
    }
}

#[test]
fn jev_provider_resolves_chunks_through_the_typesafe_api() {
    let server = Server::start(vec![Response::new(200, jev_answers(&[("TakeOurs", 0.98)]))]);
    let fixture = MergeFixture::rust_conflict(false);

    let (code, diagnostics) = exit(
        fixture
            .jev_command_for("src/lib.rs", &server.url())
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(0));
    assert!(
        diagnostics.ends_with(
            "git-weld: jev decided 1 chunk:\n\
             git-weld:   chunk 1: TakeOurs, confidence 0.98, above the 0.95 threshold: \
             jev-1.13.0 chose TakeOurs (probabilities: Manual 0.01, TakeOurs 0.99, TakeTheirs 0)\n\
             git-weld: resolved the only chunk; no conflict markers are left\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(fixture.result(), rust_versions(false).0);

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/systemone");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer ts-test-key")
    );
    let body = requests[0].json();
    assert_eq!(body["model"], "jev-1.13.0");
    assert_eq!(body["state"]["file"], "src/lib.rs");
    assert_eq!(body["state"]["language"], "Rust");
    assert_eq!(body["state"]["chunks"][0]["items"], json!(["fn alpha"]));
    assert_eq!(
        body["state"]["chunks"][0]["theirs"]["code"],
        "fn alpha() -> u32 {\n    100\n}"
    );
}

#[test]
fn jev_asks_about_every_chunk_of_a_file_in_one_request() {
    let server = Server::start(vec![Response::new(
        200,
        jev_answers(&[("TakeOurs", 0.99), ("Manual", 0.6), ("TakeTheirs", 0.97)]),
    )]);
    let fixture = MergeFixture::three_conflicts();

    let (code, diagnostics) = exit(
        fixture
            .jev_command_for("src/lib.rs", &server.url())
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(1));
    assert!(
        diagnostics.ends_with(
            "git-weld: resolved 2 of 3 chunks; 1 left for manual resolution, at lines 5-13\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(
        fixture.result(),
        format!(
            "fn alpha() -> u32 {{\n    10\n}}\n\nfn beta() -> u32 {{\n{}}}\n\n\
             fn gamma() -> u32 {{\n    31\n}}\n",
            conflict(7, "    20\n", "    2\n", "    21\n")
        )
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].json();
    assert_eq!(body["state"]["chunks"].as_array().unwrap().len(), 3);
    let questions: Vec<&String> = body["questions"].as_object().unwrap().keys().collect();
    assert_eq!(questions, ["chunk_0", "chunk_1", "chunk_2"]);
}

#[test]
fn jev_failures_fall_back_to_manual_resolution() {
    let server = Server::start(vec![
        Response::new(401, r#"{"detail": "Invalid API key"}"#),
        Response::new(200, "not json"),
        Response::new(200, jev_answers(&[("TakeOurs", 0.99)])).delay(Duration::from_secs(5)),
    ]);

    for (timeout, error) in [
        (
            "10",
            r#"HTTP 401: {"detail": "Invalid API key"} (check TYPESAFE_API_KEY)"#,
        ),
        ("10", "invalid response: expected ident at line 1 column 2"),
        ("0.3", "no answer within 300ms"),
    ] {
        let fixture = MergeFixture::rust_conflict(false);
        let started = Instant::now();

        let output = fixture
            .jev_command_for("src/lib.rs", &server.url())
            .args(["--timeout", timeout])
            .output()
            .unwrap();

        assert!(started.elapsed() < Duration::from_secs(4));
        let (code, diagnostics) = exit(output);
        assert_eq!(code, Some(1));
        assert!(
            diagnostics.ends_with(&format!(
                "git-weld: jev evaluation failed: {error}\n\
                 git-weld: 1 chunk left for manual resolution, at lines 1-9\n"
            )),
            "{diagnostics}"
        );
        assert_eq!(fixture.result(), rust_conflict_result(false));
    }
}

#[test]
fn providers_are_not_consulted_for_clean_merges_or_conflicts_outside_items() {
    // With no scripted responses, any request would fail and be reported.
    let server = Server::start(Vec::new());
    let alpha = RUST_BASE.replace("    1\n", "    10\n");
    let beta = RUST_BASE.replace("    2\n", "    20\n");
    let comment = |text: &str| format!("{RUST_BASE}\n// {text}\n");

    for (path, base, ours, theirs, code) in [
        ("src/lib.rs", RUST_BASE.to_owned(), alpha, beta, 0),
        (
            "notes.txt",
            "a\n".to_owned(),
            "b\n".to_owned(),
            "c\n".to_owned(),
            1,
        ),
        (
            "src/lib.rs",
            comment("base"),
            comment("ours"),
            comment("theirs"),
            1,
        ),
    ] {
        let fixture = MergeFixture::with_contents(&base, &ours, &theirs);

        let (status, diagnostics) = exit(
            fixture
                .jev_command_for(path, &server.url())
                .output()
                .unwrap(),
        );

        assert_eq!(status, Some(code), "{diagnostics}");
        assert!(!diagnostics.contains("git-weld: jev "), "{diagnostics}");
    }
    assert!(server.requests().is_empty());
}

#[test]
fn chunks_whose_resolutions_do_not_fit_together_keep_their_markers() {
    // Each decision deletes one method; together they leave the class empty.
    let base =
        "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n";
    let ours = "class A:\n    def f(self):\n        return 10\n\n";
    let theirs = "class A:\n\n    def g(self):\n        return 20\n";
    let fixture = MergeFixture::with_contents(base, ours, theirs);

    let (code, diagnostics) = exit(
        fixture
            .mock_command_for(
                "app.py",
                &format!(
                    "[{}, {}]",
                    decision("TakeTheirs", 0.99, "theirs deleted f"),
                    decision("TakeOurs", 0.99, "ours deleted g")
                ),
            )
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(1));
    assert!(
        diagnostics.contains(
            "git-weld: the stitched result does not parse (it has a syntax error at line "
        ),
        "{diagnostics}"
    );
    assert!(
        diagnostics.ends_with(
            "so every chunk keeps its conflict markers\n\
             git-weld: 2 chunks left for manual resolution, at lines 2-9 and 11-18\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(
        fixture.result(),
        format!(
            "class A:\n{}\n{}",
            conflict(
                7,
                "    def f(self):\n        return 10\n",
                "    def f(self):\n        return 1\n",
                ""
            ),
            conflict(
                7,
                "",
                "    def g(self):\n        return 2\n",
                "    def g(self):\n        return 20\n"
            )
        )
    );
    let resolved: Vec<_> = fixture
        .log()
        .iter()
        .map(|record| record["resolved"].clone())
        .collect();
    assert_eq!(resolved, [json!(false), json!(false)]);
}

#[test]
fn log_failures_do_not_change_the_merge_result() {
    let fixture = MergeFixture::rust_conflict(false);
    fs::create_dir(fixture.path(".git-weld.log")).unwrap();

    let (code, diagnostics) = exit(
        fixture
            .mock_command(&decision("TakeOurs", 0.99, "ours"))
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(0));
    assert!(
        diagnostics.contains("git-weld: cannot write .git-weld.log: "),
        "{diagnostics}"
    );
    assert_eq!(fixture.result(), rust_versions(false).0);
}

#[test]
fn cli_honors_git_marker_size() {
    let fixture = MergeFixture::new();
    let output = fixture
        .command()
        .args(["--marker-size", "11"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        fixture.result(),
        conflict(11, "ours\n", "base\n", "theirs\n")
    );
}

#[test]
fn input_errors_preserve_ours() {
    let fixture = MergeFixture::new();
    fs::remove_file(fixture.path("base")).unwrap();

    let output = fixture.command().output().unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("failed to read base file")
    );
    assert_eq!(fs::read(fixture.path("ours")).unwrap(), b"ours\n");
}

#[test]
fn invalid_arguments_preserve_ours() {
    for arguments in [
        vec!["--marker-size", "0"],
        vec!["--marker-size", "65536"],
        vec!["--marker-size", "invalid"],
        vec!["--provider", ""],
        vec!["--timeout", "0"],
        vec!["--timeout", "-1"],
        vec!["--timeout", "3601"],
        vec!["--timeout", "NaN"],
        vec!["--timeout", "soon"],
    ] {
        let fixture = MergeFixture::new();
        let output = fixture.command().args(arguments).output().unwrap();

        assert_eq!(output.status.code(), Some(2));
        assert!(!output.stderr.is_empty());
        assert_eq!(fs::read(fixture.path("ours")).unwrap(), b"ours\n");
    }
}

#[test]
fn help_and_version_exit_successfully() {
    for argument in ["--help", "--version"] {
        let output = Command::new(env!("CARGO_BIN_EXE_git-weld"))
            .arg(argument)
            .output()
            .unwrap();

        assert!(output.status.success());
        assert!(!output.stdout.is_empty());
    }
}

fn git_command(repository: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(repository)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repository.join("no-global-config"))
        .env("GIT_CONFIG_COUNT", "0")
        .env("LC_ALL", "C")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_TEMPLATE_DIR")
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("GIT_COMMITTER_NAME")
        .env_remove("GIT_COMMITTER_EMAIL");
    for setting in SETTINGS {
        command.env_remove(setting);
    }
    command.args(arguments);
    command
}

fn git(repository: &Path, arguments: &[&str]) -> Output {
    git_command(repository, arguments)
        .output()
        .expect("Git must be installed to run merge-driver integration tests")
}

fn git_success(repository: &Path, arguments: &[&str]) {
    let output = git(repository, arguments);
    assert!(
        output.status.success(),
        "git {arguments:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

// The driver command for Git's configuration, in the blueprint's form:
// `WELD_PROVIDER=jev git-weld -o %O -a %A -b %B -p %P`.
fn driver(environment: &str, options: &str) -> String {
    let binary = env!("CARGO_BIN_EXE_git-weld").replace('\'', "'\\''");
    format!("{environment}'{binary}' -o %O -a %A -b %B -p %P -l %L {options}")
        .trim_end()
        .to_owned()
}

// A repository where merging branch `theirs` into `main` conflicts in `path`.
fn conflicted_repository(path: &str, [base, ours, theirs]: [&str; 3], driver: &str) -> TempDir {
    let directory = tempdir().unwrap();
    let repository = directory.path();
    git_success(
        repository,
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );
    git_success(repository, &["config", "user.name", "git-weld tests"]);
    git_success(
        repository,
        &["config", "user.email", "git-weld@example.invalid"],
    );
    git_success(repository, &["config", "commit.gpgsign", "false"]);
    git_success(repository, &["config", "core.autocrlf", "false"]);
    git_success(
        repository,
        &[
            "config",
            "merge.git-weld.name",
            "git-weld Semantic Merge Driver",
        ],
    );
    git_success(repository, &["config", "merge.git-weld.driver", driver]);
    fs::write(
        repository.join(".gitattributes"),
        "*.rs merge=git-weld conflict-marker-size=11\n\
         *.py merge=git-weld conflict-marker-size=11\n",
    )
    .unwrap();
    fs::write(repository.join(path), base).unwrap();
    git_success(repository, &["add", "."]);
    git_success(repository, &["commit", "--quiet", "-m", "base"]);

    git_success(repository, &["checkout", "--quiet", "-b", "theirs"]);
    fs::write(repository.join(path), theirs).unwrap();
    git_success(repository, &["commit", "--quiet", "-am", "theirs"]);

    git_success(repository, &["checkout", "--quiet", "main"]);
    fs::write(repository.join(path), ours).unwrap();
    git_success(repository, &["commit", "--quiet", "-am", "ours"]);
    directory
}

fn assert_unmerged(repository: &Path, path: &str) {
    let unmerged = git(repository, &["ls-files", "--unmerged", "--", path]);
    assert!(unmerged.status.success());
    assert_eq!(
        String::from_utf8(unmerged.stdout).unwrap().lines().count(),
        3
    );
}

#[test]
fn git_invokes_driver_for_rust_and_python_conflicts() {
    for (path, contents, item) in [
        (
            "answer with spaces.rs",
            [
                "fn answer() -> u32 { 0 }\n",
                "fn answer() -> u32 { 1 }\n",
                "fn answer() -> u32 { 2 }\n",
            ],
            "fn answer",
        ),
        (
            "answer with spaces.py",
            [
                "def answer():\n    return 0\n",
                "def answer():\n    return 1\n",
                "def answer():\n    return 2\n",
            ],
            "def answer",
        ),
        (
            "-leading-hyphen.rs",
            [
                "fn answer() -> u32 { 0 }\n",
                "fn answer() -> u32 { 1 }\n",
                "fn answer() -> u32 { 2 }\n",
            ],
            "fn answer",
        ),
    ] {
        let directory = conflicted_repository(path, contents, &driver("", "--provider manual"));
        let repository = directory.path();

        let output = git(repository, &["merge", "--no-edit", "theirs"]);

        assert_eq!(output.status.code(), Some(1));
        let diagnostics = String::from_utf8(output.stderr).unwrap();
        assert!(
            diagnostics.contains(&format!(
                "git-weld: {path}: 1 conflict in 1 chunk (provider: manual):\n\
                 git-weld:   chunk 1: {item}\n"
            )),
            "{diagnostics}"
        );
        let [base, ours, theirs] = contents;
        let lines = |text: &str| {
            text.strip_prefix(if path.ends_with(".py") {
                "def answer():\n"
            } else {
                ""
            })
            .unwrap()
            .to_owned()
        };
        let expected = if path.ends_with(".py") {
            format!(
                "def answer():\n{}",
                conflict(11, &lines(ours), &lines(base), &lines(theirs))
            )
        } else {
            conflict(11, ours, base, theirs)
        };
        assert_eq!(fs::read_to_string(repository.join(path)).unwrap(), expected);
        assert_unmerged(repository, path);
    }
}

#[test]
fn git_merge_combines_edits_that_do_not_overlap_without_a_model() {
    let ours = RUST_BASE.replace("    1\n", "    10\n");
    let theirs = RUST_BASE.replace("    2\n", "    20\n");
    // With no scripted responses, any request would fail and be reported.
    let server = Server::start(Vec::new());
    let directory = conflicted_repository(
        "lib.rs",
        [RUST_BASE, &ours, &theirs],
        &driver("", "--provider jev"),
    );
    let repository = directory.path();

    let output = git_command(repository, &["merge", "--no-edit", "theirs"])
        .env("TYPESAFE_API_KEY", "ts-test-key")
        .env("TYPESAFE_BASE_URL", server.url())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        !String::from_utf8(output.stderr)
            .unwrap()
            .contains("git-weld")
    );
    assert_eq!(
        fs::read_to_string(repository.join("lib.rs")).unwrap(),
        RUST_BASE
            .replace("    1\n", "    10\n")
            .replace("    2\n", "    20\n")
    );
    git_success(repository, &["rev-parse", "--verify", "--quiet", "HEAD^2"]);
    assert!(server.requests().is_empty());
}

#[test]
fn git_merge_completes_when_every_chunk_is_resolved() {
    let contents = [
        "def answer():\n    return 0\n",
        "def answer():\n    return 1\n",
        "def answer():\n    return 2\n",
    ];
    let directory =
        conflicted_repository("answer.py", contents, &driver("WELD_PROVIDER=mock ", ""));
    let repository = directory.path();

    let output = git_command(repository, &["merge", "--no-edit", "theirs"])
        .env(
            "WELD_MOCK_DECISION",
            decision("TakeTheirs", 0.99, "theirs is newer"),
        )
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostics.contains(
            "git-weld: mock decided 1 chunk:\n\
             git-weld:   chunk 1: TakeTheirs, confidence 0.99, above the 0.95 threshold: \
             theirs is newer\n\
             git-weld: resolved the only chunk; no conflict markers are left\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(
        fs::read_to_string(repository.join("answer.py")).unwrap(),
        contents[2]
    );
    let unmerged = git(repository, &["ls-files", "--unmerged"]);
    assert!(unmerged.stdout.is_empty());
    git_success(repository, &["rev-parse", "--verify", "--quiet", "HEAD^2"]);
}

#[test]
fn git_merge_leaves_markers_only_around_the_chunk_with_a_manual_decision() {
    let base = format!("use std::fmt;\n\n{THREE}\nfn untouched() {{}}\n");
    let ours = base
        .replace("use std::fmt;\n", "use std::fmt;\nuse std::io;\n")
        .replace("    1\n", "    10\n")
        .replace("    2\n", "    20\n")
        .replace("    3\n", "    30\n");
    let theirs = format!("{base}\nfn delta() -> u32 {{\n    4\n}}\n")
        .replace("    1\n", "    11\n")
        .replace("    2\n", "    21\n")
        .replace("    3\n", "    31\n");
    let directory = conflicted_repository(
        "lib.rs",
        [&base, &ours, &theirs],
        &driver("", "--provider mock"),
    );
    let repository = directory.path();

    let output = git_command(repository, &["merge", "--no-edit", "theirs"])
        .env(
            "WELD_MOCK_DECISION",
            format!(
                "[{}, {}, {}]",
                decision("TakeOurs", 0.99, "ours includes theirs"),
                decision("Manual", 0.7, "both changes matter"),
                decision("TakeTheirs", 0.99, "theirs includes ours")
            ),
        )
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostics.contains(
            "git-weld: resolved 2 of 3 chunks; 1 left for manual resolution, at lines 8-16\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(
        fs::read_to_string(repository.join("lib.rs")).unwrap(),
        format!(
            "use std::fmt;\nuse std::io;\n\nfn alpha() -> u32 {{\n    10\n}}\n\n\
             fn beta() -> u32 {{\n{}}}\n\nfn gamma() -> u32 {{\n    31\n}}\n\n\
             fn untouched() {{}}\n\nfn delta() -> u32 {{\n    4\n}}\n",
            conflict(11, "    20\n", "    2\n", "    21\n")
        )
    );
    assert_unmerged(repository, "lib.rs");

    let log = read_log(repository);
    let summary: Vec<_> = log
        .iter()
        .map(|record| {
            (
                record["chunk"].clone(),
                record["items"].clone(),
                record["lines"].clone(),
                record["resolved"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                json!(1),
                json!(["fn alpha"]),
                json!({"start": 4, "end": 6}),
                json!(true)
            ),
            (
                json!(2),
                json!(["fn beta"]),
                json!({"start": 8, "end": 16}),
                json!(false)
            ),
            (
                json!(3),
                json!(["fn gamma"]),
                json!({"start": 18, "end": 20}),
                json!(true)
            ),
        ]
    );
}

#[test]
fn ollama_provider_evaluates_systemone_models_without_an_api_key() {
    let server = Server::start(vec![Response::new(
        200,
        json!({
            "model": "kev:0.8b-bf16",
            "answers": {
                "chunk_0": {
                    "type": "choice",
                    "choice": "TakeOurs",
                    "confidence": 0.99,
                    "probabilities": {"Manual": 0.0, "TakeOurs": 0.99, "TakeTheirs": 0.01},
                },
            },
            "usage": {"input_tokens": 120, "output_tokens": 0},
        })
        .to_string(),
    )]);
    let fixture = MergeFixture::rust_conflict(false);

    let (code, diagnostics) = exit(
        fixture
            .command_for("src/lib.rs")
            .args(["--provider", "ollama"])
            .env("OLLAMA_HOST", server.url())
            .env("OLLAMA_MODEL", "kev:0.8b-bf16")
            .output()
            .unwrap(),
    );

    assert_eq!(code, Some(0), "{diagnostics}");
    assert!(
        diagnostics.contains("git-weld: ollama decided 1 chunk:\n"),
        "{diagnostics}"
    );
    assert_eq!(fixture.result(), rust_versions(false).0);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/systemone");
    assert_eq!(requests[0].header("authorization"), None);
    assert_eq!(requests[0].json()["model"], "kev:0.8b-bf16");
}

#[test]
fn trims_hoisted_signatures_to_fit_the_request_limit_and_does_not_cache_trimmed_answers() {
    let server = Server::start(vec![
        Response::new(200, jev_answers(&[("TakeOurs", 0.99)])),
        Response::new(200, jev_answers(&[("TakeOurs", 0.99)])),
    ]);
    let huge_comment = format!("/// {}\n", "x".repeat(128 * 1024));
    let base = format!(
        "struct Small {{\n    id: u32,\n}}\n\n\
         {huge_comment}struct Huge {{\n    id: u32,\n}}\n\n\
         fn alpha(small: &Small, huge: &Huge) -> u32 {{\n    small.id + huge.id + 1\n}}\n"
    );
    let ours = base.replace("small.id + huge.id + 1", "small.id + huge.id + 10");
    let theirs = base.replace("small.id + huge.id + 1", "small.id + huge.id + 100");
    let fixture = MergeFixture::with_contents(&base, &ours, &theirs);
    git_success(
        fixture.directory.path(),
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );

    for _ in 0..2 {
        fs::write(fixture.path("ours"), &ours).unwrap();
        let (code, diagnostics) = exit(
            fixture
                .jev_command_for("src/lib.rs", &server.url())
                .output()
                .unwrap(),
        );
        assert_eq!(code, Some(0), "{diagnostics}");
    }

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let sent_state = &requests[0].json()["state"];
    assert_eq!(sent_state["chunks"].as_array().unwrap().len(), 1);
    assert_eq!(
        sent_state["signatures"],
        json!([{"item": "struct Small", "signature": "struct Small {\n    id: u32,\n}"}])
    );
}

#[test]
fn decision_cache_answers_hits_sends_only_misses_and_honors_no_cache() {
    let server = Server::start(vec![
        Response::new(200, jev_answers(&[("TakeOurs", 0.99), ("Manual", 0.7)])),
        Response::new(200, jev_answers(&[("TakeTheirs", 0.98)])),
        Response::new(
            200,
            jev_answers(&[("TakeOurs", 0.99), ("Manual", 0.7), ("TakeTheirs", 0.98)]),
        ),
        Response::new(400, "bad request"),
    ]);
    let fixture = MergeFixture::rust_conflict(true);
    git_success(
        fixture.directory.path(),
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );

    // Run 1: both chunks miss and are stored in `.git/git-weld/cache`.
    let (code, diagnostics) = exit(
        fixture
            .jev_command_for("src/lib.rs", &server.url())
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1), "{diagnostics}");
    assert_eq!(server.requests().len(), 1);
    assert!(
        fixture
            .directory
            .path()
            .join(".git/git-weld/cache")
            .is_file()
    );
    let cached_flags: Vec<_> = fixture
        .log()
        .iter()
        .map(|record| record["cached"].clone())
        .collect();
    assert_eq!(cached_flags, [json!(false), json!(false)]);

    // Run 2: add a third conflicting function; chunks 1 and 2 hit the cache,
    // and only chunk 3 is sent to Jev. An empty `WELD_NO_CACHE=""` is treated
    // as unset so the cache stays active.
    let edit = |suffix: &str| {
        THREE
            .replace("    1\n", &format!("    1{suffix}\n"))
            .replace("    2\n", &format!("    2{suffix}\n"))
            .replace("    3\n", &format!("    3{suffix}\n"))
    };
    fs::write(fixture.path("base"), THREE).unwrap();
    fs::write(fixture.path("ours"), edit("0")).unwrap();
    fs::write(fixture.path("theirs"), edit("00")).unwrap();

    let (code, diagnostics) = exit(
        fixture
            .jev_command_for("src/lib.rs", &server.url())
            .env("WELD_NO_CACHE", "")
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1), "{diagnostics}");
    assert!(
        diagnostics.contains("git-weld:   chunk 1: TakeOurs (cached), confidence 0.99"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("git-weld:   chunk 2: Manual (cached), confidence 0.7"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("git-weld:   chunk 3: TakeTheirs, confidence 0.98"),
        "{diagnostics}"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].json()["state"]["chunks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        requests[1].json()["state"]["chunks"][0]["items"],
        json!(["fn gamma"])
    );
    let log = fixture.log();
    let latest_cached: Vec<_> = log[2..]
        .iter()
        .map(|record| record["cached"].clone())
        .collect();
    assert_eq!(latest_cached, [json!(true), json!(true), json!(false)]);

    // Run 3: `--no-cache` bypasses the cache and asks Jev for all 3 chunks.
    fs::write(fixture.path("ours"), edit("0")).unwrap();
    let (code, diagnostics) = exit(
        fixture
            .jev_command_for("src/lib.rs", &server.url())
            .arg("--no-cache")
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1), "{diagnostics}");
    assert!(!diagnostics.contains("(cached)"), "{diagnostics}");
    assert_eq!(server.requests().len(), 3);

    // Run 4: if a new chunk misses and the provider fails (500), cached hits
    // for the other chunks still resolve their chunks.
    let four_base = format!("{THREE}\nfn delta() -> u32 {{\n    4\n}}\n");
    let four_ours = format!("{}\nfn delta() -> u32 {{\n    40\n}}\n", edit("0"));
    let four_theirs = format!("{}\nfn delta() -> u32 {{\n    400\n}}\n", edit("00"));
    fs::write(fixture.path("base"), &four_base).unwrap();
    fs::write(fixture.path("ours"), &four_ours).unwrap();
    fs::write(fixture.path("theirs"), &four_theirs).unwrap();

    let (code, diagnostics) = exit(
        fixture
            .jev_command_for("src/lib.rs", &server.url())
            .args(["--timeout", "1"])
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1), "{diagnostics}");
    assert!(
        diagnostics.contains("git-weld: jev evaluation failed: HTTP 400: bad request"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("git-weld: resolved 2 of 4 chunks; 2 left for manual resolution"),
        "{diagnostics}"
    );
}

#[test]
fn git_rebase_reuses_cached_decisions_when_replaying_the_same_conflict() {
    let server = Server::start(vec![Response::new(
        200,
        jev_answers(&[("TakeTheirs", 0.99)]),
    )]);
    let base = "\
struct User {
    x: u32,
}

fn check(user: &User) -> i32 {
    user.x as i32
}
";
    let ours = base
        .replace("x: u32,", "x: i32,")
        .replace("user.x as i32", "user.x + 1");
    let theirs = base.replace("user.x as i32", "user.x as i32 + 2");
    let driver_cmd = format!(
        "TYPESAFE_API_KEY=ts-test-key TYPESAFE_BASE_URL={} {}",
        server.url(),
        driver("", "--provider jev")
    );
    let directory = conflicted_repository("lib.rs", [base, &ours, &theirs], &driver_cmd);
    let repository = directory.path();

    // First rebase of `theirs` onto `main`: Jev is asked once (with `struct User`
    // hoisted into the state) and resolves the conflict.
    let first = git(repository, &["rebase", "main", "theirs"]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let first_resolved = fs::read_to_string(repository.join("lib.rs")).unwrap();
    assert_eq!(
        first_resolved,
        "struct User {\n    x: i32,\n}\n\nfn check(user: &User) -> i32 {\n    user.x as i32 + 2\n}\n"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].json()["state"]["signatures"],
        json!([{
            "item": "struct User",
            "base": "struct User {\n    x: u32,\n}",
            "ours": "struct User {\n    x: i32,\n}",
            "theirs": "struct User {\n    x: u32,\n}",
        }])
    );

    // Reset `theirs` back to its pre-rebase commit and rebase onto `main`
    // again: the conflict is answered from `.git/git-weld/cache` without a
    // second request to the server.
    git_success(repository, &[" reset".trim(), "--hard", "ORIG_HEAD"]);
    let second = git(repository, &["rebase", "main", "theirs"]);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    let second_diagnostics = String::from_utf8(second.stderr).unwrap();
    assert!(
        second_diagnostics.contains("TakeTheirs (cached), confidence 0.99"),
        "{second_diagnostics}"
    );
    assert_eq!(
        fs::read_to_string(repository.join("lib.rs")).unwrap(),
        first_resolved
    );
    assert_eq!(server.requests().len(), 1);
    let log = read_log(repository);
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["cached"], json!(false));
    assert_eq!(log[1]["cached"], json!(true));
}

#[test]
fn git_worktree_shares_the_decision_cache_across_worktrees() {
    let server = Server::start(vec![Response::new(200, jev_answers(&[("TakeOurs", 0.99)]))]);
    let (ours, theirs) = rust_versions(false);
    let driver_cmd = format!(
        "TYPESAFE_API_KEY=ts-test-key TYPESAFE_BASE_URL={} {}",
        server.url(),
        driver("", "--provider jev")
    );
    let directory = conflicted_repository("lib.rs", [RUST_BASE, &ours, &theirs], &driver_cmd);
    let repository = directory.path();

    // First merge in the main worktree populates `<git-common-dir>/git-weld/cache`.
    let first = git(repository, &["merge", "--no-edit", "theirs"]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(fs::read_to_string(repository.join("lib.rs")).unwrap(), ours);
    assert_eq!(server.requests().len(), 1);
    assert!(repository.join(".git/git-weld/cache").is_file());

    // Create a linked worktree at the pre-merge `ours` commit (`HEAD^1`) and
    // merge `theirs` there: the linked worktree resolves the conflict from the
    // shared cache without a second request to the provider.
    let worktree_dir = tempdir().unwrap();
    let linked = worktree_dir.path().join("linked");
    git_success(
        repository,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "linked-ours",
            linked.to_str().unwrap(),
            "HEAD^1",
        ],
    );
    assert!(linked.join(".git").is_file());

    let second = git(&linked, &["merge", "--no-edit", "theirs"]);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    let second_diagnostics = String::from_utf8(second.stderr).unwrap();
    assert!(
        second_diagnostics.contains("TakeOurs (cached), confidence 0.99"),
        "{second_diagnostics}"
    );
    assert_eq!(fs::read_to_string(linked.join("lib.rs")).unwrap(), ours);
    assert_eq!(server.requests().len(), 1);
    let log = read_log(&linked);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["cached"], json!(true));
    assert_eq!(log[0]["resolved"], json!(true));
}

#[test]
fn cargo_manifest_declares_binstall_packaging_metadata() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(manifest_dir.join("Cargo.toml"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pkg| pkg["name"] == "git-weld")
        .expect("git-weld package metadata");

    assert_eq!(package["license"], json!("MIT"));
    assert_eq!(
        package["repository"],
        json!("https://github.com/giripriyadarshan/git-weld")
    );
    assert_eq!(
        package["metadata"]["binstall"],
        json!({
            "pkg-url": "{ repo }/releases/download/v{ version }/{ name }-{ target }-v{ version }{ archive-suffix }",
            "bin-dir": "{ name }-{ target }-v{ version }/{ bin }{ binary-ext }",
            "pkg-fmt": "tgz",
            "overrides": {
                "x86_64-pc-windows-msvc": {
                    "pkg-fmt": "zip"
                },
                "aarch64-pc-windows-msvc": {
                    "pkg-fmt": "zip"
                }
            }
        })
    );
}

#[test]
fn workspace_release_metadata_and_docs_enforce_adr_0003_and_prose_standards() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().and_then(Path::parent);
    if std::env::var_os("WELD_REQUIRE_WORKSPACE_GUARDS").is_none()
        && !workspace_root.is_some_and(|root| root.join("cliff.toml").is_file())
    {
        return;
    }
    let workspace_root = workspace_root.expect("workspace root");

    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(workspace_root.join("Cargo.toml"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        metadata["metadata"]["release"],
        json!({
            "shared-version": true,
            "publish": false,
            "allow-branch": ["main"],
            "consolidate-commits": true,
            "pre-release-commit-message": "Prepare v{{version}}",
            "tag-name": "v{{version}}",
            "tag-message": "v{{version}}",
            "pre-release-hook": [
                "git-cliff",
                "--workdir",
                "../..",
                "--config",
                "cliff.toml",
                "-o",
                "../../CHANGELOG.md",
                "--tag",
                "v{{version}}",
            ],
        })
    );

    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pkg| pkg["name"] == "git-weld")
        .expect("git-weld package metadata");
    assert_eq!(package["metadata"]["release"], Value::Null);

    let cliff_toml = fs::read_to_string(workspace_root.join("cliff.toml")).unwrap();
    assert!(
        cliff_toml.contains(r#"{ message = "^Prepare v", skip = true }"#),
        "cliff.toml must skip cargo-release preparation commits"
    );
    assert!(
        cliff_toml.contains(r#"tag_pattern = "^v[0-9].*""#),
        "cliff.toml must match v<version> tags"
    );

    let changelog = fs::read_to_string(workspace_root.join("CHANGELOG.md")).unwrap();
    assert!(
        changelog.contains("## [0.1.0-rc.1]"),
        "CHANGELOG.md must include the v0.1.0-rc.1 section"
    );
    assert!(
        !changelog.contains("Prepare v0.1.0-rc.1"),
        "CHANGELOG.md must exclude release preparation commits"
    );

    let ci_workflow = fs::read_to_string(workspace_root.join(".github/workflows/ci.yml")).unwrap();
    assert!(
        ci_workflow.contains("workflow_dispatch:") && ci_workflow.contains("schedule:"),
        "ci workflow must support on-demand and scheduled runs"
    );
    assert!(
        ci_workflow.contains("actions/dependency-review-action"),
        "ci workflow must review dependency changes on pull requests"
    );
    assert!(
        ci_workflow.contains("cargo audit --deny warnings"),
        "ci workflow must audit dependencies with cargo-audit"
    );
    assert!(
        ci_workflow.contains("model-checking/kani-github-action"),
        "ci workflow must run Kani formal verification"
    );
    assert!(
        ci_workflow.contains("macos-latest") && ci_workflow.contains("windows-latest"),
        "ci workflow must run tests on macos-latest and windows-latest"
    );

    let release_workflow =
        fs::read_to_string(workspace_root.join(".github/workflows/release.yml")).unwrap();
    assert!(
        release_workflow.contains("cargo audit --deny warnings"),
        "release workflow must audit dependencies before packaging"
    );
    assert!(
        release_workflow.contains("needs: audit"),
        "package job must stay gated behind security audit"
    );
    assert!(
        release_workflow.contains("fetch-depth: 0"),
        "release workflow must fetch full git history for git-cliff"
    );
    assert!(
        release_workflow.contains("--notes-file RELEASE_NOTES.md"),
        "release workflow must publish git-cliff release notes"
    );
    assert!(
        release_workflow.contains("needs: release"),
        "publish job must stay gated behind GitHub Release packaging (ADR-0003)"
    );

    let docs_workflow =
        fs::read_to_string(workspace_root.join(".github/workflows/docs.yml")).unwrap();
    for expected in [
        "mdbook build docs",
        "actions/upload-pages-artifact",
        "actions/deploy-pages",
    ] {
        assert!(
            docs_workflow.contains(expected),
            "docs workflow must reference {expected}"
        );
    }

    let contributing = fs::read_to_string(workspace_root.join("CONTRIBUTING.md")).unwrap();
    assert!(
        contributing.contains("cargo audit --deny warnings"),
        "CONTRIBUTING.md must require cargo audit --deny warnings"
    );
    for expected in [
        "run_driver",
        "SemanticMerge",
        "SystemOneClient",
        "evaluate_with_cache",
    ] {
        assert!(
            contributing.contains(expected),
            "CONTRIBUTING.md must reference {expected}"
        );
    }

    let coding_standards = fs::read_to_string(workspace_root.join("CODING_STANDARDS.md")).unwrap();
    assert!(
        coding_standards.contains("cargo audit --deny warnings"),
        "CODING_STANDARDS.md must require cargo audit --deny warnings"
    );
    for expected in [
        "run_driver",
        "SemanticMerge",
        "SystemOneClient",
        "evaluate_with_cache",
    ] {
        assert!(
            coding_standards.contains(expected),
            "CODING_STANDARDS.md must reference {expected}"
        );
    }

    let readme = fs::read_to_string(workspace_root.join("README.md")).unwrap();
    for expected in [
        "run_driver",
        "SemanticMerge",
        "SystemOneClient",
        "evaluate_with_cache",
    ] {
        assert!(
            readme.contains(expected),
            "README.md must reference {expected}"
        );
    }

    let src_dir = manifest_dir.join("src");
    let main_rs = fs::read_to_string(src_dir.join("main.rs")).unwrap();
    assert!(
        main_rs.contains("run_driver(") && main_rs.contains("DriverOptions"),
        "main.rs must delegate merge execution to git_weld::run_driver"
    );
    assert!(
        main_rs.lines().count() < 150,
        "main.rs must stay a thin CLI adapter under 150 lines (got {})",
        main_rs.lines().count()
    );

    let lib_rs = fs::read_to_string(src_dir.join("lib.rs")).unwrap();
    assert!(
        lib_rs.contains("pub fn run_driver(") && lib_rs.contains("mod log;"),
        "lib.rs must expose run_driver and keep log internal"
    );
    assert!(
        !lib_rs.contains("pub type DriverError"),
        "lib.rs must not expose pub type DriverError"
    );
    assert!(
        !src_dir.join("ast.rs").exists() && !src_dir.join("chunk.rs").exists(),
        "ast and chunk modules must stay collapsed into semantic.rs"
    );

    let cache_rs = fs::read_to_string(src_dir.join("cache.rs")).unwrap();
    assert!(
        !cache_rs.contains("pub use crate::provider"),
        "cache.rs must not re-export crate::provider types"
    );
    let semantic_rs = fs::read_to_string(src_dir.join("semantic.rs")).unwrap();
    assert!(
        !semantic_rs.contains("ranges_overlap"),
        "semantic.rs must use Outline::shares_lineage and Chunk.covered rather than ranges_overlap"
    );

    let ollama_rs = fs::read_to_string(src_dir.join("provider/ollama.rs")).unwrap();
    assert!(
        !ollama_rs.contains("super::jev"),
        "ollama.rs must not import sideways from super::jev"
    );
    let jev_rs = fs::read_to_string(src_dir.join("provider/jev.rs")).unwrap();
    assert!(
        !jev_rs.contains("pub(super)"),
        "jev.rs must not expose pub(super) protocol helpers"
    );

    let mut prose_files = vec![
        workspace_root.join("README.md"),
        workspace_root.join("CONTRIBUTING.md"),
        workspace_root.join("CODING_STANDARDS.md"),
        workspace_root.join("GLOSSARY.md"),
        workspace_root.join("CHANGELOG.md"),
        workspace_root.join("cliff.toml"),
        workspace_root.join("docs/book.toml"),
        workspace_root.join("action.yml"),
        workspace_root.join("actions/setup/action.yml"),
    ];
    for entry in fs::read_dir(workspace_root.join(".github/workflows")).unwrap() {
        let path = entry.unwrap().path();
        if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("yml" | "yaml")
        ) {
            prose_files.push(path);
        }
    }
    for entry in fs::read_dir(workspace_root.join("examples/github-workflows")).unwrap() {
        let path = entry.unwrap().path();
        if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("yml" | "yaml")
        ) {
            prose_files.push(path);
        }
    }
    for entry in fs::read_dir(workspace_root.join("scripts/github-action")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("py") {
            prose_files.push(path);
        }
    }
    for entry in fs::read_dir(workspace_root.join("docs/adr")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            prose_files.push(path);
        }
    }
    fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_markdown(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
    collect_markdown(&workspace_root.join("docs/src"), &mut prose_files);
    for path in prose_files {
        let content = fs::read_to_string(&path).unwrap();
        assert!(
            !content.contains('\u{2014}') && !content.contains('\u{2013}'),
            "{} must not contain em dashes or en dashes",
            path.display()
        );
    }
}

#[test]
fn run_driver_in_process_handles_clean_merge_and_combined_item_notes() {
    let base =
        "fn alpha() -> u32 {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    a + b + c\n}\n";
    let ours = base.replace("= 1", "= 10");
    let theirs = base.replace("= 3", "= 30");
    let fixture = MergeFixture::with_contents(base, &ours, &theirs);

    let (outcome, diagnostics) = fixture.run_in_process("src/lib.rs", provider::MANUAL, false, &[]);

    assert_eq!(outcome.unwrap(), MergeOutcome::Resolved);
    assert_eq!(
        diagnostics,
        "git-weld: note: both sides changed fn alpha, but the edits do not overlap, \
         so they were merged line by line\n"
    );
    assert_eq!(
        fixture.result(),
        base.replace("= 1", "= 10").replace("= 3", "= 30")
    );
    let log = fixture.log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["kind"], "combined");
    assert_eq!(log[0]["item"], "fn alpha");
    assert_eq!(log[0]["divergence"], "BothModified");
}

#[test]
fn run_driver_in_process_falls_back_to_manual_resolution_on_low_confidence_or_manual_decision() {
    let fixture = MergeFixture::rust_conflict(true);
    let mock_decisions = format!(
        "[{}, {}]",
        decision("TakeOurs", 0.95, "boundary confidence"),
        decision("Manual", 0.8, "both changes matter")
    );

    let (outcome, diagnostics) = fixture.run_in_process(
        "src/lib.rs",
        "mock",
        false,
        &[("WELD_MOCK_DECISION", &mock_decisions)],
    );

    assert_eq!(outcome.unwrap(), MergeOutcome::ManualResolution);
    assert!(
        diagnostics.ends_with(
            "git-weld: mock decided 2 chunks:\n\
             git-weld:   chunk 1: TakeOurs, confidence 0.95, not above the 0.95 threshold: \
             boundary confidence\n\
             git-weld:   chunk 2: Manual, confidence 0.8: both changes matter\n\
             git-weld: 2 chunks left for manual resolution, at lines 1-9 and 11-19\n"
        ),
        "{diagnostics}"
    );
    assert_eq!(fixture.result(), rust_conflict_result(true));
    let resolved: Vec<_> = fixture
        .log()
        .iter()
        .map(|record| record["resolved"].clone())
        .collect();
    assert_eq!(resolved, [json!(false), json!(false)]);
}

#[test]
fn run_driver_in_process_returns_driver_error_and_preserves_ours_when_input_is_unreadable() {
    let fixture = MergeFixture::new();
    fs::remove_file(fixture.path("base")).unwrap();

    let (outcome, diagnostics) = fixture.run_in_process("src/lib.rs", provider::MANUAL, false, &[]);

    let error = outcome.unwrap_err();
    assert!(
        format!("{error:#}").contains("failed to read base file"),
        "{error:#}"
    );
    assert_eq!(diagnostics, "");
    assert_eq!(fs::read(fixture.path("ours")).unwrap(), b"ours\n");
}

#[test]
fn run_driver_in_process_auto_resolves_logs_and_hits_decision_cache_on_second_run() {
    let server = Server::start(vec![Response::new(200, jev_answers(&[("TakeOurs", 0.99)]))]);
    let fixture = MergeFixture::rust_conflict(false);
    git_success(
        fixture.directory.path(),
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );
    let url = server.url();
    let env = [
        ("TYPESAFE_API_KEY", "ts-test-key"),
        ("TYPESAFE_BASE_URL", url.as_str()),
        ("TYPESAFE_DEFAULT_MODEL", "jev-1.13.0"),
    ];
    let (expected_ours, _) = rust_versions(false);

    // First run evaluates via Jev, resolves `%A`, logs `cached: false`, and populates SQLite.
    let (first_outcome, first_diagnostics) =
        fixture.run_in_process("src/lib.rs", "jev", false, &env);
    assert_eq!(first_outcome.unwrap(), MergeOutcome::Resolved);
    assert!(
        first_diagnostics.contains("git-weld:   chunk 1: TakeOurs, confidence 0.99"),
        "{first_diagnostics}"
    );
    assert_eq!(fixture.result(), expected_ours);
    assert_eq!(server.requests().len(), 1);
    assert!(
        fixture
            .directory
            .path()
            .join(".git/git-weld/cache")
            .is_file()
    );

    // Second run against the same `work_dir` hits the SQLite decision cache without a network call.
    let (ours_input, _) = rust_versions(false);
    fs::write(fixture.path("ours"), ours_input).unwrap();
    let (second_outcome, second_diagnostics) =
        fixture.run_in_process("src/lib.rs", "jev", false, &env);
    assert_eq!(second_outcome.unwrap(), MergeOutcome::Resolved);
    assert!(
        second_diagnostics.contains("git-weld:   chunk 1: TakeOurs (cached), confidence 0.99"),
        "{second_diagnostics}"
    );
    assert_eq!(fixture.result(), expected_ours);
    assert_eq!(server.requests().len(), 1);

    let log = fixture.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["resolved"], json!(true));
    assert_eq!(log[0]["cached"], json!(false));
    assert_eq!(log[1]["resolved"], json!(true));
    assert_eq!(log[1]["cached"], json!(true));
}

#[test]
fn run_driver_in_process_rolls_back_all_chunks_when_stitched_syntax_fails() {
    let base =
        "class A:\n    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n";
    let ours = "class A:\n    def f(self):\n        return 10\n\n";
    let theirs = "class A:\n\n    def g(self):\n        return 20\n";
    let fixture = MergeFixture::with_contents(base, ours, theirs);
    let mock_decisions = format!(
        "[{}, {}]",
        decision("TakeTheirs", 0.99, "theirs deleted f"),
        decision("TakeOurs", 0.99, "ours deleted g")
    );

    let (outcome, diagnostics) = fixture.run_in_process(
        "app.py",
        "mock",
        false,
        &[("WELD_MOCK_DECISION", &mock_decisions)],
    );

    assert_eq!(outcome.unwrap(), MergeOutcome::ManualResolution);
    assert!(
        diagnostics.contains(
            "git-weld: the stitched result does not parse (it has a syntax error at line "
        ),
        "{diagnostics}"
    );
    assert!(
        diagnostics.ends_with(
            "so every chunk keeps its conflict markers\n\
             git-weld: 2 chunks left for manual resolution, at lines 2-9 and 11-18\n"
        ),
        "{diagnostics}"
    );
    let log = fixture.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["resolved"], json!(false));
    assert_eq!(log[1]["resolved"], json!(false));
}

#[test]
fn gemini_clef_and_openai_providers_work_through_cli() {
    let gemini_server = Server::start(vec![Response::new(
        200,
        json!({
            "answers": {
                "chunk_0": {
                    "choice": "TakeOurs",
                    "confidence": 0.99,
                    "probabilities": {"Manual": 0.0, "TakeOurs": 0.99, "TakeTheirs": 0.01}
                }
            }
        })
        .to_string(),
    )]);
    let fixture = MergeFixture::rust_conflict(false);
    let (code, diagnostics) = exit(
        fixture
            .command_for("src/lib.rs")
            .args(["--provider", "gemini"])
            .env("GEMINI_API_KEY", "gm-test-key")
            .env("GEMINI_BASE_URL", gemini_server.url())
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(0), "{diagnostics}");
    assert_eq!(fixture.result(), rust_versions(false).0);
    assert_eq!(gemini_server.requests()[0].path, "/v1beta/decisions");
    assert_eq!(
        gemini_server.requests()[0].header("x-goog-api-key"),
        Some("gm-test-key")
    );

    let clef_server = Server::start(vec![Response::new(
        200,
        json!({
            "success": true,
            "result": {
                "model": "clef-2",
                "answers": {
                    "chunk_0": {
                        "type": "choice",
                        "choice": "TakeTheirs",
                        "confidence": 0.98,
                        "probabilities": {"Manual": 0.01, "TakeOurs": 0.01, "TakeTheirs": 0.98}
                    }
                }
            }
        })
        .to_string(),
    )]);
    let fixture = MergeFixture::rust_conflict(false);
    let (code, diagnostics) = exit(
        fixture
            .command_for("src/lib.rs")
            .args(["--provider", "clef"])
            .env("CLOUDFLARE_API_TOKEN", "cf-test-token")
            .env("CLOUDFLARE_ACCOUNT_ID", "acct-1")
            .env("CLOUDFLARE_BASE_URL", clef_server.url())
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(0), "{diagnostics}");
    assert_eq!(fixture.result(), rust_versions(false).1);

    let openai_server = Server::start(vec![Response::new(
        200,
        json!({
            "model": "local-llm",
            "choices": [{
                "message": {
                    "content": r#"{"decisions":[{"decision":"TakeOurs","confidence":0.97,"reason":"ok"}]}"#
                }
            }]
        })
        .to_string(),
    )]);
    let fixture = MergeFixture::rust_conflict(false);
    let (code, diagnostics) = exit(
        fixture
            .command_for("src/lib.rs")
            .args(["--provider", "openai"])
            .env("OPENAI_BASE_URL", openai_server.url())
            .env("OPENAI_MODEL", "local-llm")
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(0), "{diagnostics}");
    assert_eq!(fixture.result(), rust_versions(false).0);
}

#[test]
fn git_invokes_driver_for_go_typescript_and_javascript_conflicts() {
    for (path, contents, item) in [
        (
            "server.go",
            [
                "package main\n\nfunc answer() int {\n\treturn 0\n}\n",
                "package main\n\nfunc answer() int {\n\treturn 1\n}\n",
                "package main\n\nfunc answer() int {\n\treturn 2\n}\n",
            ],
            "func answer",
        ),
        (
            "app.ts",
            [
                "export function answer(): number {\n  return 0;\n}\n",
                "export function answer(): number {\n  return 1;\n}\n",
                "export function answer(): number {\n  return 2;\n}\n",
            ],
            "function answer",
        ),
        (
            "app.js",
            [
                "export function answer() {\n  return 0;\n}\n",
                "export function answer() {\n  return 1;\n}\n",
                "export function answer() {\n  return 2;\n}\n",
            ],
            "function answer",
        ),
    ] {
        let directory = conflicted_repository(path, contents, &driver("", "--provider manual"));
        let repository = directory.path();
        let ext = Path::new(path).extension().unwrap().to_str().unwrap();
        fs::write(
            repository.join(".gitattributes"),
            format!("*.{ext} merge=git-weld conflict-marker-size=11\n"),
        )
        .unwrap();
        git_success(repository, &["add", ".gitattributes"]);
        git_success(repository, &["commit", "--quiet", "-m", "attrs"]);

        let output = git(repository, &["merge", "--no-edit", "theirs"]);
        assert_eq!(output.status.code(), Some(1), "{path}: {output:?}");
        let diagnostics = String::from_utf8(output.stderr).unwrap();
        assert!(
            diagnostics.contains(&format!(
                "git-weld: {path}: 1 conflict in 1 chunk (provider: manual):\n\
                 git-weld:   chunk 1: {item}\n"
            )),
            "{path}: {diagnostics}"
        );
    }
}

#[test]
fn cli_supports_threshold_dry_run_custom_labels_and_log_rotation() {
    // Stricter threshold blocks 0.97, looser threshold allows 0.90.
    let fixture = MergeFixture::rust_conflict(false);
    let (code, diagnostics) = exit(
        fixture
            .mock_command(&decision("TakeOurs", 0.97, "fairly sure"))
            .args(["--threshold", "0.98"])
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1));
    assert!(
        diagnostics.contains("not above the 0.98 threshold"),
        "{diagnostics}"
    );

    let fixture = MergeFixture::rust_conflict(false);
    let (code, diagnostics) = exit(
        fixture
            .mock_command(&decision("TakeOurs", 0.90, "confident"))
            .args(["--threshold", "0.85"])
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(0));
    assert!(
        diagnostics.contains("above the 0.85 threshold"),
        "{diagnostics}"
    );

    // Invalid threshold exits 2 and preserves ours.
    let fixture = MergeFixture::new();
    let output = fixture
        .command()
        .args(["--threshold", "0"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read(fixture.path("ours")).unwrap(), b"ours\n");

    // Dry run logs decision with resolved=false and keeps conflict markers.
    let fixture = MergeFixture::rust_conflict(false);
    let (code, diagnostics) = exit(
        fixture
            .mock_command(&decision("TakeOurs", 0.99, "would resolve"))
            .arg("--dry-run")
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1));
    assert!(
        diagnostics.contains("dry-run mode enabled"),
        "{diagnostics}"
    );
    assert_eq!(fixture.result(), rust_conflict_result(false));
    assert_eq!(fixture.log()[0]["resolved"], json!(false));

    // Custom conflict labels (including leading-hyphen labels).
    let fixture = MergeFixture::new();
    let (code, _) = exit(
        fixture
            .command()
            .args([
                "--base-label",
                "-ancestor",
                "--ours-label",
                "main",
                "--theirs-label",
                "feature",
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(code, Some(1));
    assert_eq!(
        fixture.result(),
        "<<<<<<< main\nours\n||||||| -ancestor\nbase\n=======\ntheirs\n>>>>>>> feature\n"
    );

    // Custom --log-path and --log-max-bytes rotation.
    let fixture = MergeFixture::rust_conflict(false);
    let custom_log = fixture.path("logs/decisions.jsonl");
    for _ in 0..2 {
        fs::write(fixture.path("ours"), rust_versions(false).0).unwrap();
        let (code, _) = exit(
            fixture
                .mock_command(&decision("TakeOurs", 0.99, "rotate me"))
                .arg("--log-path")
                .arg(&custom_log)
                .args(["--log-max-bytes", "100"])
                .output()
                .unwrap(),
        );
        assert_eq!(code, Some(0));
    }
    assert!(custom_log.is_file());
    assert!(fixture.path("logs/decisions.jsonl.1").is_file());
}

#[test]
fn run_driver_selective_rollback_preserves_independent_resolved_chunk() {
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
    let fixture = MergeFixture::with_contents(base, ours, theirs);
    let mock_decisions = format!(
        "[{}, {}, {}]",
        decision("TakeTheirs", 0.99, "delete f"),
        decision("TakeOurs", 0.99, "delete g"),
        decision("TakeOurs", 0.99, "keep ours other")
    );
    let (outcome, diagnostics) = fixture.run_in_process(
        "app.py",
        "mock",
        false,
        &[("WELD_MOCK_DECISION", &mock_decisions)],
    );
    assert_eq!(outcome.unwrap(), MergeOutcome::ManualResolution);
    assert!(
        diagnostics.contains("so chunks 1, 2 kept conflict markers"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("resolved 1 of 3 chunks"),
        "{diagnostics}"
    );
    let log = fixture.log();
    assert_eq!(log[0]["resolved"], json!(false));
    assert_eq!(log[1]["resolved"], json!(false));
    assert_eq!(log[2]["resolved"], json!(true));
}

#[test]
fn init_doctor_and_cache_subcommands_work_end_to_end() {
    let directory = tempdir().unwrap();
    let repo = directory.path();
    git_success(
        repo,
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );

    let run_cli = |args: &[&str], envs: &[(&str, &str)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_git-weld"));
        for setting in SETTINGS {
            cmd.env_remove(setting);
        }
        cmd.current_dir(repo).args(args);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };

    // `init` is idempotent.
    let first = run_cli(
        &["init", "--provider", "gemini", "--threshold", "0.97"],
        &[],
    );
    assert!(first.status.success(), "{first:?}");
    let attrs_once = fs::read_to_string(repo.join(".gitattributes")).unwrap();
    let exclude_once = fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
    assert!(attrs_once.contains("*.go merge=git-weld"));
    assert!(attrs_once.contains("*.ts merge=git-weld"));
    assert!(exclude_once.contains(".git-weld.log"));

    let second = run_cli(
        &["init", "--provider", "gemini", "--threshold", "0.97"],
        &[],
    );
    assert!(second.status.success(), "{second:?}");
    assert_eq!(
        fs::read_to_string(repo.join(".gitattributes")).unwrap(),
        attrs_once
    );
    assert_eq!(
        fs::read_to_string(repo.join(".git/info/exclude")).unwrap(),
        exclude_once
    );

    let cfg = git(
        repo,
        &["config", "--local", "--get", "merge.git-weld.driver"],
    );
    let driver_cfg = String::from_utf8(cfg.stdout).unwrap();
    assert!(driver_cfg.contains("--base-label %S"), "{driver_cfg}");
    assert!(driver_cfg.contains("--provider gemini"), "{driver_cfg}");
    assert!(driver_cfg.contains("--threshold 0.97"), "{driver_cfg}");

    // `doctor` offline and `--live` against local server.
    let doc_ok = run_cli(&["doctor", "--provider", "manual"], &[]);
    assert!(doc_ok.status.success(), "{doc_ok:?}");

    let server = Server::start(vec![Response::new(
        200,
        json!({
            "answers": {
                "chunk_0": {
                    "choice": "Manual",
                    "confidence": 0.9,
                    "probabilities": {"Manual": 0.9, "TakeOurs": 0.05, "TakeTheirs": 0.05}
                }
            }
        })
        .to_string(),
    )]);
    let doc_live = run_cli(
        &["doctor", "--provider", "gemini", "--live"],
        &[
            ("GEMINI_API_KEY", "gm-key"),
            ("GEMINI_BASE_URL", &server.url()),
        ],
    );
    assert!(doc_live.status.success(), "{doc_live:?}");
    assert!(
        String::from_utf8(doc_live.stdout)
            .unwrap()
            .contains("[ok] live probe:")
    );

    // `cache` stats / prune / clear.
    let stats_out = run_cli(&["cache", "stats", "--json"], &[]);
    assert!(stats_out.status.success(), "{stats_out:?}");
    let stats: Value = serde_json::from_slice(&stats_out.stdout).unwrap();
    assert_eq!(stats["total_entries"], 0);
    assert!(run_cli(&["cache", "prune"], &[]).status.success());
    assert!(run_cli(&["cache", "clear"], &[]).status.success());
}

#[test]
fn eval_subcommand_replays_merge_commits_and_reports_metrics() {
    let directory = tempdir().unwrap();
    let repo = directory.path();
    git_success(
        repo,
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );
    git_success(repo, &["config", "user.name", "git-weld tests"]);
    git_success(repo, &["config", "user.email", "git-weld@example.invalid"]);
    git_success(repo, &["config", "commit.gpgsign", "false"]);
    git_success(repo, &["config", "core.autocrlf", "false"]);

    let make_merge =
        |file: &str, base: &str, ours: &str, theirs: &str, merged: &str, branch: &str| {
            fs::write(repo.join(file), base).unwrap();
            git_success(repo, &["add", file]);
            git_success(
                repo,
                &["commit", "--quiet", "-m", &format!("base {branch}")],
            );
            git_success(repo, &["checkout", "--quiet", "-b", branch]);
            fs::write(repo.join(file), theirs).unwrap();
            git_success(
                repo,
                &["commit", "--quiet", "-am", &format!("theirs {branch}")],
            );
            git_success(repo, &["checkout", "--quiet", "main"]);
            fs::write(repo.join(file), ours).unwrap();
            git_success(
                repo,
                &["commit", "--quiet", "-am", &format!("ours {branch}")],
            );
            let _ = git(repo, &["merge", "--no-commit", "--no-ff", branch]);
            fs::write(repo.join(file), merged).unwrap();
            git_success(repo, &["add", file]);
            git_success(
                repo,
                &["commit", "--quiet", "-m", &format!("merge {branch}")],
            );
        };

    // Merge 1: resolved as TakeOurs.
    make_merge(
        "m1.rs",
        "fn a() -> u32 {\n    0\n}\n",
        "fn a() -> u32 {\n    1\n}\n",
        "fn a() -> u32 {\n    2\n}\n",
        "fn a() -> u32 {\n    1\n}\n",
        "b1",
    );
    // Merge 2: resolved as TakeTheirs.
    make_merge(
        "m2.rs",
        "fn b() -> u32 {\n    0\n}\n",
        "fn b() -> u32 {\n    1\n}\n",
        "fn b() -> u32 {\n    2\n}\n",
        "fn b() -> u32 {\n    2\n}\n",
        "b2",
    );
    // Merge 3: manually combined.
    make_merge(
        "m3.rs",
        "fn c() -> u32 {\n    0\n}\n",
        "fn c() -> u32 {\n    1\n}\n",
        "fn c() -> u32 {\n    2\n}\n",
        "fn c() -> u32 {\n    1 + 2\n}\n",
        "b3",
    );

    // Mock always answers TakeOurs at 0.99: TP=1 (m1), FP=2 (m2 & m3), precision=1/3.
    let json_out = Command::new(env!("CARGO_BIN_EXE_git-weld"))
        .current_dir(repo)
        .args(["eval", "--provider", "mock", "--json"])
        .env(
            "WELD_MOCK_DECISION",
            decision("TakeOurs", 0.99, "always ours"),
        )
        .output()
        .unwrap();
    assert!(json_out.status.success(), "{json_out:?}");
    let report: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(report["commits_scanned"], 3);
    assert_eq!(report["chunks_evaluated"], 3);
    assert_eq!(report["ground_truth"]["take_ours"], 1);
    assert_eq!(report["ground_truth"]["take_theirs"], 1);
    assert_eq!(report["ground_truth"]["manual"], 1);
    assert_eq!(report["auto_resolved"], 3);
    assert_eq!(report["true_positives"], 1);
    assert_eq!(report["false_positives"], 2);
    assert_eq!(report["calibration"][3]["count"], 3);
    assert_eq!(report["calibration"][3]["correct"], 1);

    let table_out = Command::new(env!("CARGO_BIN_EXE_git-weld"))
        .current_dir(repo)
        .args(["eval", "--provider", "manual"])
        .output()
        .unwrap();
    assert!(table_out.status.success(), "{table_out:?}");
    let table = String::from_utf8(table_out.stdout).unwrap();
    assert!(table.contains("commits scanned: 3"), "{table}");
    assert!(
        table.contains("TakeOurs=1, TakeTheirs=1, Manual=1"),
        "{table}"
    );
}

#[test]
fn report_subcommand_summarizes_git_merge_log_and_unmerged_files() {
    let directory = tempdir().unwrap();
    let repo = directory.path();
    git_success(
        repo,
        &["init", "--quiet", "--initial-branch=main", "--template="],
    );
    git_success(repo, &["config", "user.name", "git-weld tests"]);
    git_success(repo, &["config", "user.email", "git-weld@example.invalid"]);
    git_success(repo, &["config", "commit.gpgsign", "false"]);
    git_success(repo, &["config", "core.autocrlf", "false"]);
    git_success(
        repo,
        &[
            "config",
            "merge.git-weld.name",
            "git-weld Semantic Merge Driver",
        ],
    );
    git_success(repo, &["config", "merge.git-weld.recursive", "binary"]);
    let binary = env!("CARGO_BIN_EXE_git-weld").replace('\'', "'\\''");
    git_success(
        repo,
        &[
            "config",
            "merge.git-weld.driver",
            &format!("'{binary}' -o %O -a %A -b %B -p %P -l %L"),
        ],
    );
    fs::write(repo.join(".gitattributes"), "*.rs merge=git-weld\n").unwrap();
    fs::write(repo.join("resolved.rs"), "fn alpha() -> u32 {\n    1\n}\n").unwrap();
    fs::write(
        repo.join("combined.rs"),
        "fn shared() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n}\n",
    )
    .unwrap();
    fs::write(repo.join("manual.rs"), "fn beta() -> u32 {\n    1\n}\n").unwrap();
    fs::write(repo.join("Cargo.lock"), "version = 1\n").unwrap();
    git_success(repo, &["add", "."]);
    git_success(repo, &["commit", "--quiet", "-m", "base"]);

    // Branch 1: resolved.rs conflicts, combined.rs has non-overlapping edits, Cargo.lock conflicts.
    git_success(repo, &["checkout", "--quiet", "-b", "branch-one"]);
    fs::write(repo.join("resolved.rs"), "fn alpha() -> u32 {\n    2\n}\n").unwrap();
    fs::write(
        repo.join("combined.rs"),
        "fn shared() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 40;\n}\n",
    )
    .unwrap();
    fs::write(repo.join("Cargo.lock"), "version = 2\n").unwrap();
    git_success(repo, &["commit", "--quiet", "-am", "theirs one"]);

    // Branch 2: manual.rs conflicts.
    git_success(repo, &["checkout", "--quiet", "-b", "branch-two", "main"]);
    fs::write(repo.join("manual.rs"), "fn beta() -> u32 {\n    2\n}\n").unwrap();
    git_success(repo, &["commit", "--quiet", "-am", "theirs two"]);

    git_success(repo, &["checkout", "--quiet", "main"]);
    fs::write(repo.join("resolved.rs"), "fn alpha() -> u32 {\n    3\n}\n").unwrap();
    fs::write(
        repo.join("combined.rs"),
        "fn shared() {\n    let a = 10;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n}\n",
    )
    .unwrap();
    fs::write(repo.join("manual.rs"), "fn beta() -> u32 {\n    3\n}\n").unwrap();
    fs::write(repo.join("Cargo.lock"), "version = 3\n").unwrap();
    git_success(repo, &["commit", "--quiet", "-am", "ours"]);

    let run_report = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_git-weld"));
        for setting in SETTINGS {
            cmd.env_remove(setting);
        }
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", repo.join("no-global-gitconfig"))
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap()
    };

    // Missing log fails with exit code 2 unless --allow-missing is passed.
    let missing = run_report(&["report"]);
    assert_eq!(missing.status.code(), Some(2));
    let allowed = run_report(&["report", "--allow-missing", "--format", "json"]);
    assert!(allowed.status.success(), "{allowed:?}");
    let allowed_json: Value = serde_json::from_slice(&allowed.stdout).unwrap();
    assert_eq!(allowed_json["total_chunks"], 0);
    assert_eq!(allowed_json["all_resolved"], true);

    // Run branch-one merge with mock TakeOurs 0.99.
    let merge_one = Command::new("git")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global-gitconfig"))
        .env("WELD_PROVIDER", "mock")
        .env(
            "WELD_MOCK_DECISION",
            decision("TakeOurs", 0.99, "keep ours"),
        )
        .current_dir(repo)
        .args(["merge", "--no-commit", "--no-ff", "branch-one"])
        .output()
        .unwrap();
    assert_eq!(merge_one.status.code(), Some(1));

    let json_out = run_report(&["report", "--format", "json"]);
    assert!(json_out.status.success(), "{json_out:?}");
    let report: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(report["total_chunks"], 1);
    assert_eq!(report["resolved_chunks"], 1);
    assert_eq!(report["unresolved_chunks"], 0);
    assert_eq!(report["combined_items_count"], 1);
    assert_eq!(report["all_resolved"], false);
    assert_eq!(report["unmerged_files"], json!(["Cargo.lock"]));
    assert_eq!(report["unlogged_unmerged_files"], json!(["Cargo.lock"]));

    let no_git_out = run_report(&["report", "--no-git", "--format", "json"]);
    assert!(no_git_out.status.success(), "{no_git_out:?}");
    let no_git_report: Value = serde_json::from_slice(&no_git_out.stdout).unwrap();
    assert_eq!(no_git_report["unmerged_files"], json!([]));
    assert_eq!(no_git_report["all_resolved"], true);

    let md_out = run_report(&["report", "--format", "markdown"]);
    assert!(md_out.status.success(), "{md_out:?}");
    let md = String::from_utf8(md_out.stdout).unwrap();
    assert!(md.contains("### Chunk Decisions"), "{md}");
    assert!(md.contains("### Other Unmerged Files"), "{md}");
    assert!(md.contains("`Cargo.lock`"), "{md}");
    assert!(md.contains("### Non-Overlapping Combined Items"), "{md}");

    // Abort and run branch-two merge with Manual decision; both merges remain in log.
    git_success(repo, &["merge", "--abort"]);
    let merge_two = Command::new("git")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", repo.join("no-global-gitconfig"))
        .env("WELD_PROVIDER", "mock")
        .env("WELD_MOCK_DECISION", decision("Manual", 0.6, "needs human"))
        .current_dir(repo)
        .args(["merge", "--no-commit", "--no-ff", "branch-two"])
        .output()
        .unwrap();
    assert_eq!(merge_two.status.code(), Some(1));

    let full_out = run_report(&["report", "--format", "json"]);
    assert!(full_out.status.success(), "{full_out:?}");
    let full: Value = serde_json::from_slice(&full_out.stdout).unwrap();
    assert_eq!(full["total_chunks"], 2);
    assert_eq!(full["resolved_chunks"], 1);
    assert_eq!(full["unresolved_chunks"], 1);
    assert_eq!(full["unmerged_files"], json!(["manual.rs"]));
    assert_eq!(full["unlogged_unmerged_files"], json!([]));

    // `--since` after all recorded timestamps filters out historical entries.
    let future_out = run_report(&[
        "report",
        "--since",
        "2099-01-01T00:00:00Z",
        "--no-git",
        "--format",
        "json",
    ]);
    assert!(future_out.status.success(), "{future_out:?}");
    let future: Value = serde_json::from_slice(&future_out.stdout).unwrap();
    assert_eq!(future["total_chunks"], 0);
    assert_eq!(future["combined_items_count"], 0);

    // Corrupt log returns exit code 2.
    fs::write(repo.join(".git-weld.log"), "{broken json\n").unwrap();
    let corrupt = run_report(&["report"]);
    assert_eq!(corrupt.status.code(), Some(2));
}
