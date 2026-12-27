mod support;

use git_weld::{
    eval::{self, EvalOptions},
    merge::{LineMerge, Versions},
    provider::{
        self, ClefProvider, Confidence, Decision, GeminiProvider, MergeAction, OpenAiProvider,
        ProviderError, SystemOneProvider,
    },
    semantic::SemanticMerge,
    state::{SemanticState, SignatureState},
};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, time::Duration};
use support::{Response, Server};
use tempfile::tempdir;

fn state() -> SemanticState {
    let base = "fn alpha() -> u32 {\n    1\n}\n";
    let versions = Versions {
        base: base.as_bytes().to_vec(),
        ours: base.replace("    1\n", "    10\n").into_bytes(),
        theirs: base.replace("    1\n", "    100\n").into_bytes(),
    };
    let merge = LineMerge::new(&versions).unwrap();
    SemanticMerge::analyze(Path::new("src/lib.rs"), &merge)
        .semantic_state()
        .unwrap()
        .unwrap()
        .1
}

#[tokio::test]
async fn gemini_posts_input_with_x_goog_api_key_and_decodes_choice() {
    let server = Server::start(vec![Response::new(
        200,
        json!({
            "answers": {
                "chunk_0": {
                    "choice": "TakeTheirs",
                    "confidence": 0.98,
                    "probabilities": {"Manual": 0.01, "TakeOurs": 0.01, "TakeTheirs": 0.98}
                }
            },
            "usageMetadata": {"promptTokenCount": 90, "candidatesTokenCount": 0}
        })
        .to_string(),
    )]);
    let gemini = GeminiProvider::new(&server.url(), "gm-test-key", "gemini-decision-2")
        .unwrap()
        .with_retries(1, Duration::from_millis(5));

    let evaluation = provider::evaluate(&gemini, &state(), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!evaluation.trimmed);
    assert_eq!(
        evaluation.decisions,
        [Decision::new(
            MergeAction::TakeTheirs,
            Confidence::new(0.98).unwrap(),
            "gemini-decision-2 chose TakeTheirs \
             (probabilities: Manual 0.01, TakeOurs 0.01, TakeTheirs 0.98)"
        )]
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1beta/decisions");
    assert_eq!(requests[0].header("x-goog-api-key"), Some("gm-test-key"));
    assert_eq!(requests[0].header("authorization"), None);
    let body = requests[0].json();
    assert_eq!(body["model"], "gemini-decision-2");
    let input = body["input"].as_str().expect("input must be a string");
    assert_eq!(
        serde_json::from_str::<Value>(input).unwrap(),
        serde_json::to_value(state()).unwrap()
    );
    assert_eq!(body["questions"]["chunk_0"]["type"], "choice");
    assert_eq!(
        gemini.cache_key().as_deref(),
        Some("gemini:gemini-decision-2:gemini-choice-v2")
    );
}

#[tokio::test]
async fn gemini_formats_google_error_and_retries_503() {
    let server = Server::start(vec![
        Response::new(
            503,
            r#"{"error":{"status":"UNAVAILABLE","message":"try again"}}"#,
        ),
        Response::new(
            403,
            r#"{"error":{"status":"PERMISSION_DENIED","message":"bad key"}}"#,
        ),
    ]);
    let gemini = GeminiProvider::new(&server.url(), "gm-test-key", "gemini-decision-2")
        .unwrap()
        .with_retries(1, Duration::from_millis(5));

    let error = provider::evaluate(&gemini, &state(), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderError::Http {
            status: 403,
            message: "PERMISSION_DENIED: bad key (check GEMINI_API_KEY)".to_owned(),
        }
    );
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn clef_posts_workers_ai_request_and_decodes_wrapped_response() {
    let server = Server::start(vec![Response::new(
        200,
        json!({
            "success": true,
            "result": {
                "model": "clef-2",
                "answers": {
                    "chunk_0": {
                        "type": "choice",
                        "choice": "TakeOurs",
                        "confidence": 0.99,
                        "probabilities": {"Manual": 0.0, "TakeOurs": 0.99, "TakeTheirs": 0.01}
                    }
                }
            }
        })
        .to_string(),
    )]);
    let clef = ClefProvider::new(
        &server.url(),
        "acct-123",
        "cf-test-token",
        "@cf/cloudflare/clef-2",
    )
    .unwrap()
    .with_retries(1, Duration::from_millis(5));

    let evaluation = provider::evaluate(&clef, &state(), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!evaluation.trimmed);
    assert_eq!(evaluation.decisions[0].decision, MergeAction::TakeOurs);

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].path,
        "/client/v4/accounts/acct-123/ai/run/@cf/cloudflare/clef-2"
    );
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer cf-test-token")
    );
    let body = requests[0].json();
    assert_eq!(body["model"], "clef-2");
    assert_eq!(body["state"], serde_json::to_value(state()).unwrap());
    assert_eq!(
        clef.cache_key().as_deref(),
        Some("clef:@cf/cloudflare/clef-2:clef-choice-v1")
    );
}

#[tokio::test]
async fn openai_posts_structured_schema_and_decodes_local_without_key() {
    let server = Server::start(vec![Response::new(
        200,
        json!({
            "model": "local-llm",
            "choices": [{
                "message": {
                    "content": r#"{"decisions":[{"decision":"Manual","confidence":0.55,"reason":"both edits needed"}]}"#
                }
            }]
        })
        .to_string(),
    )]);
    let openai = OpenAiProvider::new(&server.url(), None, "local-llm")
        .unwrap()
        .with_retries(1, Duration::from_millis(5));

    let evaluation = provider::evaluate(&openai, &state(), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!evaluation.trimmed);
    assert_eq!(
        evaluation.decisions,
        [Decision::new(
            MergeAction::Manual,
            Confidence::new(0.55).unwrap(),
            "both edits needed"
        )]
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(requests[0].header("authorization"), None);
    let body = requests[0].json();
    assert_eq!(body["temperature"], 0.0);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
    let confidence_schema = body["response_format"]["json_schema"]["schema"]["properties"]
        ["decisions"]["items"]["properties"]["confidence"]
        .as_object()
        .unwrap();
    assert!(!confidence_schema.contains_key("minimum"));
    assert!(!confidence_schema.contains_key("maximum"));
}

#[tokio::test]
async fn openai_omits_temperature_for_reasoning_and_gpt5_models() {
    for model in ["o3-mini", "gpt-5"] {
        let server = Server::start(vec![Response::new(
            200,
            json!({
                "model": model,
                "choices": [{
                    "message": {
                        "content": r#"{"decisions":[{"decision":"TakeOurs","confidence":0.99,"reason":"ok"}]}"#
                    }
                }]
            })
            .to_string(),
        )]);
        let openai = OpenAiProvider::new(&server.url(), None, model)
            .unwrap()
            .with_retries(0, Duration::from_millis(5));

        let evaluation = provider::evaluate(&openai, &state(), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(evaluation.decisions[0].decision, MergeAction::TakeOurs);

        let body = server.requests()[0].json();
        assert!(
            !body.as_object().unwrap().contains_key("temperature"),
            "expected temperature omitted for {model}: {body}"
        );
        let confidence_schema = body["response_format"]["json_schema"]["schema"]["properties"]
            ["decisions"]["items"]["properties"]["confidence"]
            .as_object()
            .unwrap();
        assert!(!confidence_schema.contains_key("minimum"));
        assert!(!confidence_schema.contains_key("maximum"));
    }
}

#[tokio::test]
async fn gemini_trims_oversized_signatures_and_marks_trimmed() {
    let server = Server::start(vec![Response::new(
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
    let mut oversized = state();
    oversized.signatures = vec![
        SignatureState {
            item: "struct Small".to_owned(),
            signature: Some("struct Small;".to_owned()),
            base: None,
            ours: None,
            theirs: None,
            chunks: vec![0],
        },
        SignatureState {
            item: "struct Huge".to_owned(),
            signature: Some("x".repeat(512 * 1024)),
            base: None,
            ours: None,
            theirs: None,
            chunks: vec![0],
        },
    ];
    let gemini = GeminiProvider::new(&server.url(), "gm-test-key", "gemini-decision-2")
        .unwrap()
        .with_retries(0, Duration::from_millis(5));
    let evaluation = provider::evaluate(&gemini, &oversized, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(evaluation.trimmed);
    let input_str = server.requests()[0].json()["input"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        serde_json::from_str::<Value>(&input_str).unwrap()["signatures"],
        json!([{"item": "struct Small", "signature": "struct Small;"}])
    );
}

#[tokio::test]
async fn clef_rejects_more_than_64_chunks_with_too_many_chunks() {
    let clef = ClefProvider::new(
        "http://127.0.0.1:9",
        "acct-123",
        "cf-test-token",
        "@cf/cloudflare/clef-2",
    )
    .unwrap();
    let mut oversized = state();
    let chunk = oversized.chunks[0].clone();
    oversized.chunks = vec![chunk; 65];
    let error = provider::evaluate(&clef, &oversized, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ProviderError::TooManyChunks {
            chunks: 65,
            limit: 64,
        }
    );
}

#[test]
fn eval_repo_reuses_http_keep_alive_connection_across_multiple_files() {
    let dir = tempdir().unwrap();
    let repo = dir.path();
    let run_git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(repo)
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
    };
    run_git(&["init", "--quiet", "--initial-branch=main", "--template="]);
    run_git(&["config", "user.name", "git-weld tests"]);
    run_git(&["config", "user.email", "git-weld@example.invalid"]);
    run_git(&["config", "commit.gpgsign", "false"]);
    run_git(&["config", "core.autocrlf", "false"]);

    for (file, func, branch) in [("a.rs", "first", "b1"), ("b.rs", "second", "b2")] {
        fs::write(
            repo.join(file),
            format!("fn {func}() -> u32 {{\n    0\n}}\n"),
        )
        .unwrap();
        run_git(&["add", "--", file]);
        run_git(&["commit", "--quiet", "-m", "base"]);

        run_git(&["checkout", "--quiet", "-b", branch]);
        fs::write(
            repo.join(file),
            format!("fn {func}() -> u32 {{\n    2\n}}\n"),
        )
        .unwrap();
        run_git(&["add", "--", file]);
        run_git(&["commit", "--quiet", "-m", "theirs"]);

        run_git(&["checkout", "--quiet", "main"]);
        fs::write(
            repo.join(file),
            format!("fn {func}() -> u32 {{\n    1\n}}\n"),
        )
        .unwrap();
        run_git(&["add", "--", file]);
        run_git(&["commit", "--quiet", "-m", "ours"]);

        let _ = Command::new("git")
            .current_dir(repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", repo.join(".missing-gitconfig"))
            .args(["merge", "--no-commit", "--no-ff", branch])
            .output()
            .unwrap();
        fs::write(
            repo.join(file),
            format!("fn {func}() -> u32 {{\n    1\n}}\n"),
        )
        .unwrap();
        run_git(&["add", "--", file]);
        run_git(&["commit", "--quiet", "-m", "merge"]);
    }

    let ok_response = || {
        Response::new(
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
        )
    };
    let server = Server::start_keep_alive(vec![ok_response(), ok_response()]);
    let url = server.url();
    let options = EvalOptions {
        repo,
        rev_range: None,
        max_commits: 10,
        provider: "gemini",
        threshold: 0.95,
        timeout: Duration::from_secs(5),
        no_cache: true,
    };
    let report = eval::evaluate_repo(&options, &|key| match key {
        "GEMINI_API_KEY" => Some("gm-test-key".to_owned()),
        "GEMINI_BASE_URL" => Some(url.clone()),
        _ => None,
    })
    .unwrap();

    assert_eq!(report.files_evaluated, 2);
    assert_eq!(report.chunks_evaluated, 2);
    assert_eq!(report.provider_errors, 0);
    assert_eq!(report.auto_resolved, 2);
    assert_eq!(report.true_positives, 2);
    assert_eq!(server.requests().len(), 2);
    assert_eq!(server.accepted_connections(), 1);
}
