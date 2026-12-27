//! OpenAI-compatible structured-output Chat Completions provider.
//!
//! Sends the plain-text [`SemanticState`] with `response_format` constrained
//! by [`Decision::json_schema`]. Note that generative models report
//! self-assessed confidence rather than calibrated System One probabilities.

use super::{
    Decision, Env, Evaluation, ProviderError, SystemOneProvider,
    http::{
        AuthHeader, Retry, bearer_header, config, fmt_client_debug, http_client, invalid,
        is_loopback, send_json_request, summarize, trim_and_encode, trim_model, validate_base_url,
    },
};
use crate::state::SemanticState;
use async_trait::async_trait;
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fmt, time::Duration};

const MAX_REQUEST_BYTES: usize = 256 * 1024;
const PROMPT_REVISION: &str = "openai-schema-v1";
const SYSTEM_PROMPT: &str = "You evaluate three-way Git merge conflicts chunk by chunk. \
For each chunk in the user message, return exactly one decision object in order:\n\
- `TakeOurs`: `ours` exactly as written already preserves the change in `theirs` or an \
equivalent change, so nothing from `theirs` is lost.\n\
- `TakeTheirs`: `theirs` exactly as written already preserves the change in `ours` or an \
equivalent change, so nothing from `ours` is lost.\n\
- `Manual`: neither version alone is complete, the changes contradict each other, or you are \
unsure.\n\
Set `confidence` conservatively between 0 and 1. Return only JSON matching the schema.";

pub struct OpenAiProvider {
    client: Client,
    endpoint: Url,
    authorization: Option<AuthHeader>,
    model: String,
    retry: Retry,
}

impl OpenAiProvider {
    pub const NAME: &str = "openai";
    pub const API_KEY_ENV: &str = "OPENAI_API_KEY";
    pub const MODEL_ENV: &str = "OPENAI_MODEL";
    pub const BASE_URL_ENV: &str = "OPENAI_BASE_URL";
    pub const DEFAULT_BASE_URL: &str = "https://api.openai.com";
    pub const DEFAULT_MODEL: &str = "gpt-4.1-mini";

    /// Builds a client for an OpenAI-compatible `/v1/chat/completions`
    /// endpoint. `base_url` must use https for remote hosts; `api_key` is
    /// required for remote hosts and optional for loopback servers.
    pub fn new(base_url: &str, api_key: Option<&str>, model: &str) -> Result<Self, ProviderError> {
        let model = trim_model(Self::MODEL_ENV, model)?;
        let endpoint = openai_endpoint(base_url.trim())?;
        let authorization = match api_key {
            Some(key) => Some(bearer_header(Self::API_KEY_ENV, key)?),
            None if is_loopback(&endpoint) => None,
            None => return Err(config(format!("{} is not set", Self::API_KEY_ENV))),
        };
        let client = http_client(&endpoint)?;
        Ok(Self {
            client,
            endpoint,
            authorization,
            model,
            retry: Retry::default(),
        })
    }

    /// Reads `OPENAI_BASE_URL`, `OPENAI_MODEL`, and `OPENAI_API_KEY` (required
    /// unless `OPENAI_BASE_URL` points to loopback).
    pub fn from_env(env: Env) -> Result<Self, ProviderError> {
        let setting = |key: &str, default: &str| {
            env(key)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        let api_key = env(Self::API_KEY_ENV).filter(|value| !value.trim().is_empty());
        Self::new(
            &setting(Self::BASE_URL_ENV, Self::DEFAULT_BASE_URL),
            api_key.as_deref(),
            &setting(Self::MODEL_ENV, Self::DEFAULT_MODEL),
        )
    }

    pub fn with_retries(mut self, max_retries: u32, initial_backoff: Duration) -> Self {
        self.retry.max_retries = max_retries;
        self.retry.initial_backoff = initial_backoff;
        self
    }
}

impl fmt::Debug for OpenAiProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_client_debug(
            "OpenAiProvider",
            self.endpoint.as_str(),
            &self.model,
            self.authorization.is_some(),
            formatter,
        )
    }
}

#[async_trait]
impl SystemOneProvider for OpenAiProvider {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn cache_key(&self) -> Option<String> {
        Some(format!("{}:{}:{PROMPT_REVISION}", Self::NAME, self.model))
    }

    async fn evaluate(&self, state: &SemanticState) -> Result<Evaluation, ProviderError> {
        let (body, trimmed) = encode_request(&self.model, state)?;
        let response = send_json_request(
            &self.client,
            &self.endpoint,
            self.authorization.as_ref(),
            Self::API_KEY_ENV,
            self.retry,
            body,
            format_openai_error,
        )
        .await?;
        let decisions = decode_response(&response, state.chunks.len())?;
        Ok(Evaluation::new(decisions, trimmed))
    }
}

fn openai_endpoint(base_url: &str) -> Result<Url, ProviderError> {
    let mut url = validate_base_url(OpenAiProvider::BASE_URL_ENV, base_url, base_url)?;
    let trimmed_path = url.path().trim_end_matches('/');
    let base_path = trimmed_path
        .strip_suffix("/v1/chat/completions")
        .or_else(|| trimmed_path.strip_suffix("/v1"))
        .unwrap_or(trimmed_path);
    let path = format!("{base_path}/v1/chat/completions");
    url.set_path(&path);
    Ok(url)
}

fn batch_schema() -> Value {
    let mut item_schema = Decision::json_schema();
    if let Some(map) = item_schema.as_object_mut() {
        map.remove("$schema");
        if let Some(confidence) = map
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|properties| properties.get_mut("confidence"))
            .and_then(Value::as_object_mut)
        {
            confidence.remove("minimum");
            confidence.remove("maximum");
        }
    }
    json!({
        "type": "object",
        "properties": {
            "decisions": {
                "type": "array",
                "items": item_schema,
            }
        },
        "required": ["decisions"],
        "additionalProperties": false,
    })
}

fn supports_temperature(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    !["o1", "o3", "o4", "gpt-5"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    messages: [Message; 2],
    response_format: ResponseFormat,
}

#[derive(Serialize)]
struct Message {
    role: &'static str,
    content: String,
}

#[derive(Serialize)]
struct ResponseFormat {
    #[serde(rename = "type")]
    kind: &'static str,
    json_schema: JsonSchemaSpec,
}

#[derive(Serialize)]
struct JsonSchemaSpec {
    name: &'static str,
    strict: bool,
    schema: Value,
}

fn encode_request(model: &str, state: &SemanticState) -> Result<(Vec<u8>, bool), ProviderError> {
    let schema = batch_schema();
    let temperature = supports_temperature(model).then_some(0.0);
    trim_and_encode(state, MAX_REQUEST_BYTES, |candidate| {
        let request = ChatRequest {
            model,
            temperature,
            messages: [
                Message {
                    role: "system",
                    content: SYSTEM_PROMPT.to_owned(),
                },
                Message {
                    role: "user",
                    content: candidate.to_string(),
                },
            ],
            response_format: ResponseFormat {
                kind: "json_schema",
                json_schema: JsonSchemaSpec {
                    name: "merge_decisions",
                    strict: true,
                    schema: schema.clone(),
                },
            },
        };
        serde_json::to_vec(&request).map_err(|error| {
            ProviderError::Transport(format!("cannot encode the request: {error}"))
        })
    })
}

#[derive(Deserialize)]
struct ChatResponse {
    #[serde(default)]
    #[allow(dead_code)]
    model: Option<String>,
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: ResponseMessage,
}

#[derive(Deserialize)]
struct ResponseMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchDecisions {
    decisions: Vec<Decision>,
}

fn decode_response(body: &[u8], expected_count: usize) -> Result<Vec<Decision>, ProviderError> {
    let response: ChatResponse =
        serde_json::from_slice(body).map_err(|error| invalid(error.to_string()))?;
    let choice = response
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| invalid("choices is empty".to_owned()))?;
    if let Some(refusal) = choice
        .message
        .refusal
        .filter(|text| !text.trim().is_empty())
    {
        return Err(invalid(format!("model refused: {}", summarize(&refusal))));
    }
    let content = choice
        .message
        .content
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| invalid("choices[0].message.content is missing".to_owned()))?;
    let batch: BatchDecisions =
        serde_json::from_str(&content).map_err(|error| invalid(error.to_string()))?;
    if batch.decisions.len() != expected_count {
        return Err(invalid(format!(
            "decision count {} does not match chunk count {expected_count}",
            batch.decisions.len()
        )));
    }
    Ok(batch.decisions)
}

fn format_openai_error(status: StatusCode, raw_body: &str, api_key_env: &str) -> String {
    #[derive(Deserialize)]
    struct ErrorEnvelope {
        error: ErrorBody,
    }
    #[derive(Deserialize)]
    struct ErrorBody {
        #[serde(default)]
        message: Option<String>,
    }
    let extracted = serde_json::from_str::<ErrorEnvelope>(raw_body)
        .ok()
        .and_then(|envelope| envelope.error.message)
        .filter(|message| !message.trim().is_empty())
        .map_or_else(|| summarize(raw_body), |message| summarize(&message));
    if status == StatusCode::UNAUTHORIZED {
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
    };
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
    fn reads_configuration_allows_loopback_without_key_and_redacts_debug() {
        let remote =
            OpenAiProvider::from_env(&test_env(&[("OPENAI_API_KEY", "sk-secret")])).unwrap();
        assert_eq!(
            remote.endpoint.as_str(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(remote.model, "gpt-4.1-mini");
        assert_eq!(
            remote.cache_key().as_deref(),
            Some("openai:gpt-4.1-mini:openai-schema-v1")
        );
        let debug = format!("{remote:?}");
        assert!(debug.contains("[REDACTED]"), "{debug}");
        assert!(!debug.contains("sk-secret"), "{debug}");

        let local = OpenAiProvider::from_env(&test_env(&[(
            "OPENAI_BASE_URL",
            "http://127.0.0.1:8080/v1",
        )]))
        .unwrap();
        assert_eq!(
            local.endpoint.as_str(),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
        assert!(local.authorization.is_none());

        assert_eq!(
            OpenAiProvider::from_env(&test_env(&[]))
                .unwrap_err()
                .to_string(),
            "OPENAI_API_KEY is not set"
        );
    }

    #[test]
    fn batch_schema_validates_structured_decisions_and_encodes_request() {
        let schema = batch_schema();
        let validator = jsonschema::validator_for(&schema).unwrap();
        assert!(validator.is_valid(&json!({
            "decisions": [{"decision": "TakeOurs", "confidence": 0.98, "reason": "ok"}]
        })));
        assert!(!validator.is_valid(&json!({
            "decisions": [{"decision": "TakeBoth", "confidence": 0.5, "reason": ""}]
        })));
        let confidence_schema =
            schema["properties"]["decisions"]["items"]["properties"]["confidence"]
                .as_object()
                .unwrap();
        assert!(!confidence_schema.contains_key("minimum"));
        assert!(!confidence_schema.contains_key("maximum"));

        let s = state();
        let (body, trimmed) = encode_request("gpt-4.1-mini", &s).unwrap();
        assert!(!trimmed);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["temperature"], 0.0);
        assert_eq!(parsed["response_format"]["type"], "json_schema");
        assert_eq!(parsed["response_format"]["json_schema"]["strict"], true);
        assert_eq!(parsed["messages"][1]["content"], s.to_string());

        for model in [
            "o1",
            "o1-mini",
            "O1-pro",
            "o3",
            "o3-mini",
            "o4",
            "O4-mini",
            "gpt-5",
            "GPT-5-mini",
        ] {
            let (body, _) = encode_request(model, &s).unwrap();
            let parsed: Value = serde_json::from_slice(&body).unwrap();
            assert!(
                !parsed.as_object().unwrap().contains_key("temperature"),
                "expected temperature to be omitted for {model}: {parsed}"
            );
        }
        for model in ["gpt-4.1-mini", "gpt-4o", "o2-custom", "local-llm"] {
            let (body, _) = encode_request(model, &s).unwrap();
            let parsed: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(parsed["temperature"], 0.0, "model: {model}");
        }
    }

    #[test]
    fn decodes_chat_response_and_rejects_refusals_and_count_mismatches() {
        let ok = json!({
            "model": "gpt-4.1-mini",
            "choices": [{
                "message": {
                    "content": r#"{"decisions":[{"decision":"TakeOurs","confidence":0.97,"reason":"ours includes theirs"}]}"#
                }
            }]
        });
        assert_eq!(
            decode_response(&serde_json::to_vec(&ok).unwrap(), 1).unwrap(),
            [Decision::new(
                MergeAction::TakeOurs,
                Confidence::new(0.97).unwrap(),
                "ours includes theirs"
            )]
        );

        let refused = json!({
            "choices": [{"message": {"refusal": "cannot comply"}}]
        });
        assert_eq!(
            decode_response(&serde_json::to_vec(&refused).unwrap(), 1).unwrap_err(),
            ProviderError::InvalidResponse("model refused: cannot comply".to_owned())
        );

        assert_eq!(
            decode_response(&serde_json::to_vec(&ok).unwrap(), 2).unwrap_err(),
            ProviderError::InvalidResponse(
                "decision count 1 does not match chunk count 2".to_owned()
            )
        );
    }
}
