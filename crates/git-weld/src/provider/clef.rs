//! Cloudflare Workers AI Clef decision models (`@cf/cloudflare/clef-2`,
//! `@cf/cloudflare/clef`, `@cf/cloudflare/clef-flash`).

use super::{
    Decision, Env, Evaluation, ProviderError, SystemOneProvider,
    http::{
        AuthHeader, ChoiceAnswer, Questions, Retry, bearer_header, config, decode_choice_answers,
        fmt_client_debug, http_client, invalid, send_json_request, summarize, trim_and_encode,
        trim_model, validate_base_url,
    },
};
use crate::state::SemanticState;
use async_trait::async_trait;
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, time::Duration};

const MAX_REQUEST_BYTES: usize = 128 * 1024;
const MAX_QUESTIONS: usize = 64;
const PROMPT_REVISION: &str = "clef-choice-v1";

pub struct ClefProvider {
    client: Client,
    endpoint: Url,
    authorization: AuthHeader,
    model: String,
    retry: Retry,
}

impl ClefProvider {
    pub const NAME: &str = "clef";
    pub const API_TOKEN_ENV: &str = "CLOUDFLARE_API_TOKEN";
    pub const ACCOUNT_ID_ENV: &str = "CLOUDFLARE_ACCOUNT_ID";
    pub const MODEL_ENV: &str = "CLOUDFLARE_CLEF_MODEL";
    pub const BASE_URL_ENV: &str = "CLOUDFLARE_BASE_URL";
    pub const DEFAULT_BASE_URL: &str = "https://api.cloudflare.com";
    pub const DEFAULT_MODEL: &str = "@cf/cloudflare/clef-2";

    /// Builds a client for Cloudflare Workers AI Clef models. `base_url` must
    /// use https; plain http is accepted only for loopback hosts.
    pub fn new(
        base_url: &str,
        account_id: &str,
        api_token: &str,
        model: &str,
    ) -> Result<Self, ProviderError> {
        let authorization = bearer_header(Self::API_TOKEN_ENV, api_token)?;
        let account_id = validate_account_id(account_id)?;
        let model = validate_model_path(model)?;
        let endpoint = clef_endpoint(base_url.trim(), &account_id, &model)?;
        let client = http_client(&endpoint)?;
        Ok(Self {
            client,
            endpoint,
            authorization,
            model,
            retry: Retry::default(),
        })
    }

    /// Reads `CLOUDFLARE_API_TOKEN` (required), `CLOUDFLARE_ACCOUNT_ID`
    /// (required), `CLOUDFLARE_BASE_URL`, and `CLOUDFLARE_CLEF_MODEL`.
    pub fn from_env(env: Env) -> Result<Self, ProviderError> {
        let api_token = env(Self::API_TOKEN_ENV)
            .ok_or_else(|| config(format!("{} is not set", Self::API_TOKEN_ENV)))?;
        let account_id = env(Self::ACCOUNT_ID_ENV)
            .ok_or_else(|| config(format!("{} is not set", Self::ACCOUNT_ID_ENV)))?;
        let setting = |key: &str, default: &str| {
            env(key)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        Self::new(
            &setting(Self::BASE_URL_ENV, Self::DEFAULT_BASE_URL),
            &account_id,
            &api_token,
            &setting(Self::MODEL_ENV, Self::DEFAULT_MODEL),
        )
    }

    pub fn with_retries(mut self, max_retries: u32, initial_backoff: Duration) -> Self {
        self.retry.max_retries = max_retries;
        self.retry.initial_backoff = initial_backoff;
        self
    }
}

impl fmt::Debug for ClefProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_client_debug(
            "ClefProvider",
            self.endpoint.as_str(),
            &self.model,
            true,
            formatter,
        )
    }
}

#[async_trait]
impl SystemOneProvider for ClefProvider {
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
            Self::API_TOKEN_ENV,
            self.retry,
            body,
            format_cloudflare_error,
        )
        .await?;
        let decisions = decode_response(&response, &self.model, state.chunks.len())?;
        Ok(Evaluation::new(decisions, trimmed))
    }
}

fn validate_account_id(account_id: &str) -> Result<String, ProviderError> {
    let trimmed = account_id.trim();
    if trimmed.is_empty() {
        return Err(config(format!("{} is empty", ClefProvider::ACCOUNT_ID_ENV)));
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(config(format!(
            "{} must contain only ASCII letters, digits, hyphens, or underscores",
            ClefProvider::ACCOUNT_ID_ENV
        )));
    }
    Ok(trimmed.to_owned())
}

fn validate_model_path(model: &str) -> Result<String, ProviderError> {
    let model = trim_model(ClefProvider::MODEL_ENV, model)?;
    if model.contains("..")
        || model.contains('?')
        || model.contains('#')
        || model.bytes().any(|byte| byte.is_ascii_whitespace())
    {
        return Err(config(format!(
            "{} `{model}` is not a valid model path",
            ClefProvider::MODEL_ENV
        )));
    }
    Ok(model)
}

fn clef_endpoint(base_url: &str, account_id: &str, model: &str) -> Result<Url, ProviderError> {
    let mut url = validate_base_url(ClefProvider::BASE_URL_ENV, base_url, base_url)?;
    let trimmed_path = url.path().trim_end_matches('/');
    let base_path = trimmed_path
        .strip_suffix("/client/v4")
        .unwrap_or(trimmed_path);
    let model_path = model.trim_start_matches('/');
    let path = format!("{base_path}/client/v4/accounts/{account_id}/ai/run/{model_path}");
    url.set_path(&path);
    Ok(url)
}

#[derive(Serialize)]
struct ClefRequest<'a> {
    model: &'a str,
    state: &'a SemanticState,
    questions: Questions,
}

fn encode_request(model: &str, state: &SemanticState) -> Result<(Vec<u8>, bool), ProviderError> {
    let model = model.rsplit('/').next().unwrap_or(model);
    trim_and_encode(state, MAX_REQUEST_BYTES, |candidate| {
        let request = ClefRequest {
            model,
            state: candidate,
            questions: Questions(candidate.chunks.len()),
        };
        serde_json::to_vec(&request).map_err(|error| {
            ProviderError::Transport(format!("cannot encode the request: {error}"))
        })
    })
}

#[derive(Deserialize)]
struct CloudflareErrorItem {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct ClefPayload {
    #[serde(default)]
    model: Option<String>,
    answers: BTreeMap<String, ChoiceAnswer>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ClefEnvelope {
    Wrapped {
        success: bool,
        #[serde(default)]
        result: Option<ClefPayload>,
        #[serde(default)]
        errors: Vec<CloudflareErrorItem>,
    },
    Direct(ClefPayload),
}

fn decode_response(
    body: &[u8],
    configured_model: &str,
    count: usize,
) -> Result<Vec<Decision>, ProviderError> {
    let envelope: ClefEnvelope =
        serde_json::from_slice(body).map_err(|error| invalid(error.to_string()))?;
    let payload = match envelope {
        ClefEnvelope::Wrapped {
            success: true,
            result: Some(payload),
            ..
        } => payload,
        ClefEnvelope::Wrapped {
            success: false,
            errors,
            ..
        } => {
            let messages: Vec<String> = errors
                .into_iter()
                .filter_map(|item| item.message)
                .filter(|message| !message.trim().is_empty())
                .collect();
            let detail = if messages.is_empty() {
                "cloudflare returned success=false".to_owned()
            } else {
                messages.join("; ")
            };
            return Err(invalid(detail));
        }
        ClefEnvelope::Wrapped {
            success: true,
            result: None,
            ..
        } => return Err(invalid("result is missing".to_owned())),
        ClefEnvelope::Direct(payload) => payload,
    };
    let model_label = payload
        .model
        .filter(|model| !model.trim().is_empty())
        .unwrap_or_else(|| configured_model.to_owned());
    decode_choice_answers(&model_label, &payload.answers, count, false)
}

fn format_cloudflare_error(status: StatusCode, raw_body: &str, api_key_env: &str) -> String {
    #[derive(Deserialize)]
    struct ErrorBody {
        #[serde(default)]
        errors: Vec<CloudflareErrorItem>,
    }
    let extracted = serde_json::from_str::<ErrorBody>(raw_body)
        .ok()
        .and_then(|body| {
            let msgs: Vec<String> = body
                .errors
                .into_iter()
                .filter_map(|item| item.message)
                .filter(|m| !m.trim().is_empty())
                .collect();
            (!msgs.is_empty()).then(|| summarize(&msgs.join("; ")))
        })
        .unwrap_or_else(|| summarize(raw_body));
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
    use crate::provider::{Confidence, MergeAction};
    use serde_json::json;

    #[test]
    fn reads_configuration_normalizes_urls_and_redacts_debug() {
        let provider = ClefProvider::from_env(&test_env(&[
            ("CLOUDFLARE_API_TOKEN", " cf-secret\n"),
            ("CLOUDFLARE_ACCOUNT_ID", "acct_123-abc"),
        ]))
        .unwrap();
        assert_eq!(
            provider.endpoint.as_str(),
            "https://api.cloudflare.com/client/v4/accounts/acct_123-abc/ai/run/@cf/cloudflare/clef-2"
        );
        assert_eq!(
            provider.cache_key().as_deref(),
            Some("clef:@cf/cloudflare/clef-2:clef-choice-v1")
        );
        let debug = format!("{provider:?}");
        assert!(debug.contains("@cf/cloudflare/clef-2"), "{debug}");
        assert!(debug.contains("[REDACTED]"), "{debug}");
        assert!(!debug.contains("cf-secret"), "{debug}");

        let with_v4 = ClefProvider::from_env(&test_env(&[
            ("CLOUDFLARE_API_TOKEN", "cf-secret"),
            ("CLOUDFLARE_ACCOUNT_ID", "acct1"),
            ("CLOUDFLARE_BASE_URL", "https://cf.example/client/v4/"),
            ("CLOUDFLARE_CLEF_MODEL", "@cf/cloudflare/clef-flash"),
        ]))
        .unwrap();
        assert_eq!(
            with_v4.endpoint.as_str(),
            "https://cf.example/client/v4/accounts/acct1/ai/run/@cf/cloudflare/clef-flash"
        );

        assert_eq!(
            ClefProvider::from_env(&test_env(&[]))
                .unwrap_err()
                .to_string(),
            "CLOUDFLARE_API_TOKEN is not set"
        );
        assert_eq!(
            ClefProvider::from_env(&test_env(&[("CLOUDFLARE_API_TOKEN", "cf-secret")]))
                .unwrap_err()
                .to_string(),
            "CLOUDFLARE_ACCOUNT_ID is not set"
        );
    }

    #[test]
    fn rejects_invalid_account_ids_models_and_insecure_urls() {
        for (url, account, token, model, expected) in [
            (
                "https://api.cloudflare.com",
                "bad/account",
                "cf-secret",
                "@cf/cloudflare/clef-2",
                "CLOUDFLARE_ACCOUNT_ID must contain only ASCII letters, digits, hyphens, or underscores",
            ),
            (
                "https://api.cloudflare.com",
                "acct1",
                "cf-secret",
                "@cf/cloudflare/../evil",
                "CLOUDFLARE_CLEF_MODEL `@cf/cloudflare/../evil` is not a valid model path",
            ),
            (
                "http://api.cloudflare.com",
                "acct1",
                "cf-secret",
                "@cf/cloudflare/clef-2",
                "CLOUDFLARE_BASE_URL `http://api.cloudflare.com` must use https \
                 (plain http is allowed only for localhost)",
            ),
        ] {
            let error = ClefProvider::new(url, account, token, model).unwrap_err();
            assert_eq!(error, ProviderError::Config(expected.to_owned()));
        }
    }

    #[test]
    fn decodes_wrapped_and_direct_responses_and_rejects_errors() {
        let wrapped = json!({
            "success": true,
            "result": {
                "model": "clef-2",
                "answers": {
                    "chunk_0": {
                        "type": "choice",
                        "choice": "TakeTheirs",
                        "confidence": 0.99,
                        "probabilities": {"Manual": 0.0, "TakeOurs": 0.01, "TakeTheirs": 0.99}
                    }
                }
            }
        });
        assert_eq!(
            decode_response(
                &serde_json::to_vec(&wrapped).unwrap(),
                "@cf/cloudflare/clef-2",
                1
            )
            .unwrap(),
            [Decision::new(
                MergeAction::TakeTheirs,
                Confidence::new(0.99).unwrap(),
                "clef-2 chose TakeTheirs (probabilities: Manual 0, TakeOurs 0.01, TakeTheirs 0.99)"
            )]
        );

        let direct = json!({
            "answers": {
                "chunk_0": {
                    "choice": "TakeOurs",
                    "confidence": 0.96,
                    "probabilities": {"Manual": 0.02, "TakeOurs": 0.96, "TakeTheirs": 0.02}
                }
            }
        });
        assert!(
            decode_response(
                &serde_json::to_vec(&direct).unwrap(),
                "@cf/cloudflare/clef-2",
                1
            )
            .unwrap()[0]
                .reason
                .starts_with("@cf/cloudflare/clef-2 chose TakeOurs")
        );

        let failed = json!({
            "success": false,
            "errors": [{"message": "rate limit reached"}]
        });
        assert_eq!(
            decode_response(
                &serde_json::to_vec(&failed).unwrap(),
                "@cf/cloudflare/clef-2",
                1
            )
            .unwrap_err(),
            ProviderError::InvalidResponse("rate limit reached".to_owned())
        );

        let http_err = r#"{"errors":[{"message":"Authentication error"}]}"#;
        assert_eq!(
            format_cloudflare_error(StatusCode::UNAUTHORIZED, http_err, "CLOUDFLARE_API_TOKEN"),
            "Authentication error (check CLOUDFLARE_API_TOKEN)"
        );
    }

    fn state() -> SemanticState {
        use crate::{
            merge::{LineMerge, Versions},
            semantic::SemanticMerge,
        };
        use std::path::Path;

        let base = "fn alpha() -> u32 {\n    1\n}\n";
        let versions = Versions {
            base: base.as_bytes().to_vec(),
            ours: base.replace("1\n", "10\n").into_bytes(),
            theirs: base.replace("1\n", "100\n").into_bytes(),
        };
        let merge = LineMerge::new(&versions).unwrap();
        SemanticMerge::analyze(Path::new("src/lib.rs"), &merge)
            .semantic_state()
            .unwrap()
            .unwrap()
            .1
    }

    #[test]
    fn encodes_only_trailing_model_slug_in_request_body() {
        let s = state();
        for (configured, slug) in [
            ("@cf/cloudflare/clef-2", "clef-2"),
            ("@cf/cloudflare/clef-flash", "clef-flash"),
            ("clef-2", "clef-2"),
        ] {
            let (body, trimmed) = encode_request(configured, &s).unwrap();
            assert!(!trimmed);
            let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(parsed["model"], slug);
        }
    }

    #[tokio::test]
    async fn rejects_more_than_64_chunks_before_sending() {
        let provider = ClefProvider::new(
            "http://127.0.0.1:9",
            "acct-1",
            "cf-key",
            "@cf/cloudflare/clef-2",
        )
        .unwrap();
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
