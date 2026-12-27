//! Google Gemini Decisions API (`gemini-decision-2`, `gemini-decision-1`)
//! over `POST /v1beta/decisions`.
//!
//! All chunks of a file go out in one request with the semantic state in
//! `input` and one `choice` question per chunk (up to 1,000 per request).
//! Gemini sorts choice keys in UTF-8 byte order, so `Manual` naturally precedes
//! `TakeOurs` and `TakeTheirs` on tie-breaks.

use super::{
    Decision, Env, Evaluation, ProviderError, SystemOneProvider,
    http::{
        AuthHeader, ChoiceAnswer, Questions, Retry, api_key_header, config, decode_choice_answers,
        fmt_client_debug, http_client, invalid, send_json_request, summarize, trim_and_encode,
        trim_model, validate_base_url,
    },
};
use crate::state::SemanticState;
use async_trait::async_trait;
use reqwest::{Client, StatusCode, Url, header::HeaderName};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, time::Duration};

const MAX_REQUEST_BYTES: usize = 512 * 1024;
const MAX_QUESTIONS: usize = 1000;
const PROMPT_REVISION: &str = "gemini-choice-v2";

pub struct GeminiProvider {
    client: Client,
    endpoint: Url,
    authorization: AuthHeader,
    model: String,
    retry: Retry,
}

impl GeminiProvider {
    pub const NAME: &str = "gemini";
    pub const API_KEY_ENV: &str = "GEMINI_API_KEY";
    pub const MODEL_ENV: &str = "GEMINI_DECISION_MODEL";
    pub const BASE_URL_ENV: &str = "GEMINI_BASE_URL";
    pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";
    pub const DEFAULT_MODEL: &str = "gemini-decision-2";

    /// Builds a client for a Gemini Decisions API endpoint. `base_url` must
    /// use https; plain http is accepted only for loopback hosts.
    pub fn new(base_url: &str, api_key: &str, model: &str) -> Result<Self, ProviderError> {
        let authorization = api_key_header(
            Self::API_KEY_ENV,
            HeaderName::from_static("x-goog-api-key"),
            api_key,
        )?;
        let model = trim_model(Self::MODEL_ENV, model)?;
        let endpoint = gemini_endpoint(Self::BASE_URL_ENV, base_url, base_url.trim())?;
        let client = http_client(&endpoint)?;
        Ok(Self {
            client,
            endpoint,
            authorization,
            model,
            retry: Retry::default(),
        })
    }

    /// Reads `GEMINI_API_KEY` (required), `GEMINI_BASE_URL`, and
    /// `GEMINI_DECISION_MODEL`.
    pub fn from_env(env: Env) -> Result<Self, ProviderError> {
        let api_key = env(Self::API_KEY_ENV)
            .ok_or_else(|| config(format!("{} is not set", Self::API_KEY_ENV)))?;
        let setting = |key: &str, default: &str| {
            env(key)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        Self::new(
            &setting(Self::BASE_URL_ENV, Self::DEFAULT_BASE_URL),
            &api_key,
            &setting(Self::MODEL_ENV, Self::DEFAULT_MODEL),
        )
    }

    pub fn with_retries(mut self, max_retries: u32, initial_backoff: Duration) -> Self {
        self.retry.max_retries = max_retries;
        self.retry.initial_backoff = initial_backoff;
        self
    }
}

impl fmt::Debug for GeminiProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_client_debug(
            "GeminiProvider",
            self.endpoint.as_str(),
            &self.model,
            true,
            formatter,
        )
    }
}

#[async_trait]
impl SystemOneProvider for GeminiProvider {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn cache_key(&self) -> Option<String> {
        Some(format!("{}:{}:{PROMPT_REVISION}", Self::NAME, self.model))
    }

    async fn evaluate(&self, state: &SemanticState) -> Result<Evaluation, ProviderError> {
        if state.chunks.len() > MAX_QUESTIONS {
            return Err(ProviderError::TooManyChunks {
                chunks: state.chunks.len(),
                limit: MAX_QUESTIONS,
            });
        }
        let (body, trimmed) = encode_request(&self.model, state)?;
        let response = send_json_request(
            &self.client,
            &self.endpoint,
            Some(&self.authorization),
            Self::API_KEY_ENV,
            self.retry,
            body,
            format_google_error,
        )
        .await?;
        let decisions = decode_response(&response, &self.model, state.chunks.len())?;
        Ok(Evaluation::new(decisions, trimmed))
    }
}

fn gemini_endpoint(name: &str, display_url: &str, candidate: &str) -> Result<Url, ProviderError> {
    let mut url = validate_base_url(name, display_url, candidate)?;
    let trimmed_path = url.path().trim_end_matches('/');
    let base_path = trimmed_path
        .strip_suffix("/v1beta/decisions")
        .or_else(|| trimmed_path.strip_suffix("/v1beta"))
        .unwrap_or(trimmed_path);
    let path = format!("{base_path}/v1beta/decisions");
    url.set_path(&path);
    Ok(url)
}

#[derive(Serialize)]
struct GeminiRequest<'a> {
    model: &'a str,
    input: String,
    questions: Questions,
}

fn encode_request(model: &str, state: &SemanticState) -> Result<(Vec<u8>, bool), ProviderError> {
    trim_and_encode(state, MAX_REQUEST_BYTES, |candidate| {
        let input = serde_json::to_string(candidate).map_err(|error| {
            ProviderError::Transport(format!("cannot encode the request: {error}"))
        })?;
        let request = GeminiRequest {
            model,
            input,
            questions: Questions(candidate.chunks.len()),
        };
        serde_json::to_vec(&request).map_err(|error| {
            ProviderError::Transport(format!("cannot encode the request: {error}"))
        })
    })
}

#[derive(Deserialize)]
struct GeminiResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(rename = "modelVersion", default)]
    model_version: Option<String>,
    answers: BTreeMap<String, ChoiceAnswer>,
}

fn decode_response(
    body: &[u8],
    configured_model: &str,
    count: usize,
) -> Result<Vec<Decision>, ProviderError> {
    let response: GeminiResponse =
        serde_json::from_slice(body).map_err(|error| invalid(error.to_string()))?;
    let model_label = response
        .model
        .or(response.model_version)
        .filter(|model| !model.trim().is_empty())
        .unwrap_or_else(|| configured_model.to_owned());
    decode_choice_answers(&model_label, &response.answers, count, false)
}

#[derive(Deserialize)]
struct GoogleErrorEnvelope {
    error: GoogleErrorBody,
}

#[derive(Deserialize)]
struct GoogleErrorBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

fn format_google_error(status: StatusCode, raw_body: &str, api_key_env: &str) -> String {
    let extracted = serde_json::from_str::<GoogleErrorEnvelope>(raw_body)
        .ok()
        .map_or_else(
            || summarize(raw_body),
            |envelope| match (envelope.error.status, envelope.error.message) {
                (Some(code), Some(msg)) => summarize(&format!("{code}: {msg}")),
                (None, Some(msg)) => summarize(&msg),
                (Some(code), None) => summarize(&code),
                (None, None) => summarize(raw_body),
            },
        );
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        format!("{extracted} (check {api_key_env})")
            .trim_start()
            .to_owned()
    } else {
        extracted
    }
}

#[cfg(test)]
mod tests {
    use super::{super::test_env, *};
    use crate::{
        merge::{LineMerge, Versions},
        provider::{Confidence, MergeAction},
        semantic::SemanticMerge,
        state::SignatureState,
    };
    use serde_json::{Value, json};
    use std::path::Path;

    const BASE: &str = "fn alpha() -> u32 {\n    1\n}\n";

    fn state() -> SemanticState {
        let versions = Versions {
            base: BASE.as_bytes().to_vec(),
            ours: BASE.replace("1\n", "10\n").into_bytes(),
            theirs: BASE.replace("1\n", "100\n").into_bytes(),
        };
        let merge = LineMerge::new(&versions).unwrap();
        SemanticMerge::analyze(Path::new("src/lib.rs"), &merge)
            .semantic_state()
            .unwrap()
            .unwrap()
            .1
    }

    #[test]
    fn reads_configuration_normalizes_urls_and_redacts_debug() {
        let defaults =
            GeminiProvider::from_env(&test_env(&[("GEMINI_API_KEY", " gm-secret\n")])).unwrap();
        assert_eq!(
            defaults.endpoint.as_str(),
            "https://generativelanguage.googleapis.com/v1beta/decisions"
        );
        assert_eq!(defaults.model, "gemini-decision-2");
        assert_eq!(defaults.authorization.name.as_str(), "x-goog-api-key");
        assert!(defaults.authorization.value.is_sensitive());
        assert_eq!(
            defaults.cache_key().as_deref(),
            Some("gemini:gemini-decision-2:gemini-choice-v2")
        );

        for candidate in [
            "https://generativelanguage.googleapis.com",
            "https://generativelanguage.googleapis.com/",
            "https://generativelanguage.googleapis.com/v1beta",
            "https://generativelanguage.googleapis.com/v1beta/",
            "https://generativelanguage.googleapis.com/v1beta/decisions",
        ] {
            let endpoint = gemini_endpoint("GEMINI_BASE_URL", candidate, candidate).unwrap();
            assert_eq!(
                endpoint.as_str(),
                "https://generativelanguage.googleapis.com/v1beta/decisions"
            );
        }

        let custom = GeminiProvider::from_env(&test_env(&[
            ("GEMINI_API_KEY", "gm-secret"),
            ("GEMINI_BASE_URL", "https://proxy.example/gemini/"),
            ("GEMINI_DECISION_MODEL", "gemini-decision-1"),
        ]))
        .unwrap();
        assert_eq!(
            custom.endpoint.as_str(),
            "https://proxy.example/gemini/v1beta/decisions"
        );
        let debug = format!("{custom:?}");
        assert!(debug.contains("gemini-decision-1"), "{debug}");
        assert!(debug.contains("[REDACTED]"), "{debug}");
        assert!(!debug.contains("gm-secret"), "{debug}");

        assert_eq!(
            GeminiProvider::from_env(&test_env(&[]))
                .unwrap_err()
                .to_string(),
            "GEMINI_API_KEY is not set"
        );
    }

    #[test]
    fn rejects_unsafe_or_invalid_settings() {
        for (base_url, api_key, model, message) in [
            (
                "https://generativelanguage.googleapis.com",
                "  ",
                "gemini-decision-2",
                "GEMINI_API_KEY is empty",
            ),
            (
                "https://generativelanguage.googleapis.com",
                "bad key",
                "gemini-decision-2",
                "GEMINI_API_KEY must be printable ASCII without spaces",
            ),
            (
                "https://generativelanguage.googleapis.com",
                "gm-secret",
                " ",
                "GEMINI_DECISION_MODEL is empty",
            ),
            (
                "http://generativelanguage.googleapis.com",
                "gm-secret",
                "gemini-decision-2",
                "GEMINI_BASE_URL `http://generativelanguage.googleapis.com` must use https \
                 (plain http is allowed only for localhost)",
            ),
            (
                "https://user:pass@generativelanguage.googleapis.com",
                "gm-secret",
                "gemini-decision-2",
                "GEMINI_BASE_URL must not contain credentials",
            ),
        ] {
            let error = GeminiProvider::new(base_url, api_key, model).unwrap_err();
            assert_eq!(error, ProviderError::Config(message.to_owned()));
        }
    }

    #[test]
    fn encodes_input_with_alphabetical_choice_keys_and_trims_over_512_kib() {
        let mut s = state();
        let (body, trimmed) = encode_request("gemini-decision-2", &s).unwrap();
        assert!(!trimmed);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["model"], "gemini-decision-2");
        let input_str = parsed["input"].as_str().expect("input must be a string");
        assert_eq!(
            serde_json::from_str::<Value>(input_str).unwrap(),
            serde_json::to_value(&s).unwrap()
        );
        assert_eq!(parsed["questions"]["chunk_0"]["type"], "choice");
        let text = String::from_utf8(body).unwrap();
        let pos = |needle: &str| text.find(needle).unwrap();
        assert!(pos("\"Manual\":") < pos("\"TakeOurs\":"));
        assert!(pos("\"TakeOurs\":") < pos("\"TakeTheirs\":"));

        s.signatures = vec![
            SignatureState {
                item: "fn small".to_owned(),
                signature: Some("fn small() -> u32".to_owned()),
                base: None,
                ours: None,
                theirs: None,
                chunks: vec![0],
            },
            SignatureState {
                item: "struct Huge".to_owned(),
                signature: Some("x".repeat(MAX_REQUEST_BYTES)),
                base: None,
                ours: None,
                theirs: None,
                chunks: vec![0],
            },
        ];
        let (body, trimmed) = encode_request("gemini-decision-2", &s).unwrap();
        assert!(trimmed);
        assert!(body.len() <= MAX_REQUEST_BYTES);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        let input: Value = serde_json::from_str(parsed["input"].as_str().unwrap()).unwrap();
        assert_eq!(
            input["signatures"],
            json!([{"item": "fn small", "signature": "fn small() -> u32"}])
        );
    }

    #[test]
    fn decodes_responses_with_or_without_model_field_and_formats_google_errors() {
        let without_model = json!({
            "answers": {
                "chunk_0": {
                    "choice": "TakeOurs",
                    "confidence": 0.98,
                    "probabilities": {"Manual": 0.01, "TakeOurs": 0.98, "TakeTheirs": 0.01}
                }
            },
            "usageMetadata": {"promptTokenCount": 50, "candidatesTokenCount": 0}
        });
        assert_eq!(
            decode_response(
                &serde_json::to_vec(&without_model).unwrap(),
                "gemini-decision-2",
                1
            )
            .unwrap(),
            [Decision::new(
                MergeAction::TakeOurs,
                Confidence::new(0.98).unwrap(),
                "gemini-decision-2 chose TakeOurs \
                 (probabilities: Manual 0.01, TakeOurs 0.98, TakeTheirs 0.01)"
            )]
        );

        let with_version = json!({
            "modelVersion": "gemini-decision-2-001",
            "answers": {
                "chunk_0": {
                    "type": "choice",
                    "choice": "Manual",
                    "confidence": 0.6,
                    "probabilities": {"Manual": 0.6, "TakeOurs": 0.2, "TakeTheirs": 0.2}
                }
            }
        });
        assert!(
            decode_response(
                &serde_json::to_vec(&with_version).unwrap(),
                "gemini-decision-2",
                1
            )
            .unwrap()[0]
                .reason
                .starts_with("gemini-decision-2-001 chose Manual")
        );

        let err_body =
            r#"{"error":{"code":403,"message":"API key not valid","status":"PERMISSION_DENIED"}}"#;
        assert_eq!(
            format_google_error(StatusCode::FORBIDDEN, err_body, "GEMINI_API_KEY"),
            "PERMISSION_DENIED: API key not valid (check GEMINI_API_KEY)"
        );
        assert_eq!(
            format_google_error(StatusCode::BAD_REQUEST, err_body, "GEMINI_API_KEY"),
            "PERMISSION_DENIED: API key not valid"
        );
    }

    #[tokio::test]
    async fn rejects_more_than_1000_chunks_before_sending() {
        let provider =
            GeminiProvider::new("http://127.0.0.1:9", "gm-key", "gemini-decision-2").unwrap();
        let mut s = state();
        let chunk = s.chunks[0].clone();
        s.chunks = vec![chunk; MAX_QUESTIONS + 1];
        let error = provider.evaluate(&s).await.unwrap_err();
        assert_eq!(
            error,
            ProviderError::TooManyChunks {
                chunks: MAX_QUESTIONS + 1,
                limit: MAX_QUESTIONS,
            }
        );
    }
}
