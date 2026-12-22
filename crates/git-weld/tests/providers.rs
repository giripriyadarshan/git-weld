mod support;

use git_weld::{
    merge::{LineMerge, Versions},
    provider::{
        self, ClefProvider, Confidence, Decision, GeminiProvider, MergeAction, OpenAiProvider,
        ProviderError,
    },
    semantic::SemanticMerge,
    state::{SemanticState, SignatureState},
};
use serde_json::json;
use std::{path::Path, time::Duration};
use support::{Response, Server};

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
    assert_eq!(body["input"], serde_json::to_value(state()).unwrap());
    assert_eq!(body["questions"]["chunk_0"]["type"], "choice");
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
    assert_eq!(body["model"], "@cf/cloudflare/clef-2");
    assert_eq!(body["state"], serde_json::to_value(state()).unwrap());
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
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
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
    assert_eq!(
        server.requests()[0].json()["input"]["signatures"],
        json!([{"item": "struct Small", "signature": "struct Small;"}])
    );
}
