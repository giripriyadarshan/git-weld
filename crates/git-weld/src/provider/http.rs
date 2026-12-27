//! Shared HTTP transport, endpoint validation, priority-based hoisted
//! signature trimming, Choice question encoding/decoding, and the
//! `/v1/systemone` wire protocol used by [`super::JevProvider`] and
//! [`super::OllamaProvider`].

use super::{Confidence, Decision, Evaluation, MergeAction, ProviderError, error_chain};
use crate::state::{SemanticState, SignatureState};
use reqwest::{
    Client, StatusCode, Url,
    header::{self, HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize, Serializer, ser::SerializeMap};
use std::{collections::BTreeMap, fmt, net::IpAddr, time::Duration};

// The question asked about every chunk. `chunk` is the chunk's path in the
// state, such as `chunks[0]`; see `SemanticState` for its fields.
fn instructions(chunk: &str) -> String {
    format!(
        "`{chunk}` is one chunk of whole code items that two sides of a merge changed in \
         different ways. Which version of it should the merged file contain?"
    )
}

// Jev 1.13 leans toward the first option, and Gemini sorts choice keys in
// UTF-8 byte order (Manual < TakeOurs < TakeTheirs), so the safe option comes
// first.
pub(super) const CHOICE_OPTIONS: [MergeAction; 3] = [
    MergeAction::Manual,
    MergeAction::TakeOurs,
    MergeAction::TakeTheirs,
];

fn criterion(option: MergeAction, chunk: &str) -> String {
    match option {
        MergeAction::Manual => format!(
            "Neither version alone. The merged chunk needs changes from both `{chunk}.ours` and \
             `{chunk}.theirs`, the two changes contradict each other, or the right result is \
             unclear."
        ),
        MergeAction::TakeOurs => format!(
            "`{chunk}.ours` exactly as it is (null means the chunk is removed). It already \
             includes the change made in `{chunk}.theirs` or an equivalent one, so nothing from \
             `{chunk}.theirs` is lost."
        ),
        MergeAction::TakeTheirs => format!(
            "`{chunk}.theirs` exactly as it is (null means the chunk is removed). It already \
             includes the change made in `{chunk}.ours` or an equivalent one, so nothing from \
             `{chunk}.ours` is lost."
        ),
    }
}

// Roughly the 32k tokens Jev 1.13 accepts for the state and one question.
const MAX_REQUEST_BYTES: usize = 128 * 1024;
const PROMPT_REVISION: &str = "systemone-choice-v1";
const MAX_ERROR_CHARS: usize = 200;
const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug)]
pub(super) struct AuthHeader {
    pub(super) name: HeaderName,
    pub(super) value: HeaderValue,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Retry {
    pub(super) max_retries: u32,
    pub(super) initial_backoff: Duration,
    pub(super) max_backoff: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            max_retries: 2,
            initial_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(2),
        }
    }
}

impl Retry {
    fn backoff(self, attempt: u32) -> Duration {
        self.initial_backoff
            .saturating_mul(2_u32.saturating_pow(attempt))
            .min(self.max_backoff)
    }
}

pub(super) struct SystemOneClient {
    client: Client,
    endpoint: Url,
    authorization: Option<AuthHeader>,
    api_key_env: &'static str,
    model: String,
    retry: Retry,
}

impl SystemOneClient {
    pub(super) fn new(
        endpoint: Url,
        model: String,
        authorization: Option<AuthHeader>,
        api_key_env: &'static str,
    ) -> Result<Self, ProviderError> {
        let client = http_client(&endpoint)?;
        Ok(Self {
            client,
            endpoint,
            authorization,
            api_key_env,
            model,
            retry: Retry::default(),
        })
    }

    pub(super) fn with_retries(mut self, max_retries: u32, initial_backoff: Duration) -> Self {
        self.retry.max_retries = max_retries;
        self.retry.initial_backoff = initial_backoff;
        self
    }

    #[cfg(test)]
    pub(super) fn endpoint(&self) -> &str {
        self.endpoint.as_str()
    }

    #[cfg(test)]
    pub(super) fn model(&self) -> &str {
        &self.model
    }

    pub(super) fn cache_key(&self, provider_name: &str) -> String {
        format!("{provider_name}:{}:{PROMPT_REVISION}", self.model)
    }

    pub(super) fn fmt_debug(
        &self,
        struct_name: &str,
        formatter: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        fmt_client_debug(
            struct_name,
            self.endpoint.as_str(),
            &self.model,
            self.authorization.is_some(),
            formatter,
        )
    }

    pub(super) async fn evaluate(
        &self,
        state: &SemanticState,
    ) -> Result<Evaluation, ProviderError> {
        let (body, trimmed) = encode_request(&self.model, state)?;
        let response = send_json_request(
            &self.client,
            &self.endpoint,
            self.authorization.as_ref(),
            self.api_key_env,
            self.retry,
            body,
            default_http_error,
        )
        .await?;
        let decisions = decisions(&response, state.chunks.len())?;
        Ok(Evaluation::new(decisions, trimmed))
    }
}

impl fmt::Debug for SystemOneClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_debug("SystemOneClient", formatter)
    }
}

pub(super) fn fmt_client_debug(
    struct_name: &str,
    endpoint: &str,
    model: &str,
    has_auth: bool,
    formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let authorization = has_auth.then_some("[REDACTED]");
    formatter
        .debug_struct(struct_name)
        .field("endpoint", &endpoint)
        .field("model", &model)
        .field("authorization", &authorization)
        .finish_non_exhaustive()
}

fn encode_request(model: &str, state: &SemanticState) -> Result<(Vec<u8>, bool), ProviderError> {
    trim_and_encode(state, MAX_REQUEST_BYTES, |candidate| {
        let request = Request {
            model,
            state: candidate,
            questions: Questions(candidate.chunks.len()),
        };
        serde_json::to_vec(&request).map_err(|error| {
            ProviderError::Transport(format!("cannot encode the request: {error}"))
        })
    })
}

/// Encodes `state` within `max_bytes`, dropping hoisted signatures by priority
/// when needed: un-fittable signatures first, then unchanged non-type items,
/// then unchanged types/containers, and changed signatures last (ties broken
/// by largest serialized byte size).
pub(super) fn trim_and_encode(
    state: &SemanticState,
    max_bytes: usize,
    serialize: impl Fn(&SemanticState) -> Result<Vec<u8>, ProviderError>,
) -> Result<(Vec<u8>, bool), ProviderError> {
    let priorities: Vec<u8> = state.signatures.iter().map(signature_priority).collect();
    let sizes: Vec<usize> = state
        .signatures
        .iter()
        .map(|signature| serde_json::to_vec(signature).map_or(0, |bytes| bytes.len()))
        .collect();
    let mut active = vec![true; state.signatures.len()];
    trim_active_signatures(
        &priorities,
        &sizes,
        max_bytes,
        &mut active,
        |active_mask| {
            if active_mask.iter().all(|&flag| flag) {
                return serialize(state);
            }
            let mut candidate = state.clone();
            candidate.signatures = state
                .signatures
                .iter()
                .zip(active_mask)
                .filter(|&(_, &keep)| keep)
                .map(|(signature, _)| signature.clone())
                .collect();
            serialize(&candidate)
        },
        Vec::len,
    )
}

fn trim_active_signatures<O>(
    priorities: &[u8],
    sizes: &[usize],
    max_bytes: usize,
    active: &mut [bool],
    mut encode: impl FnMut(&[bool]) -> Result<O, ProviderError>,
    len_of: impl Fn(&O) -> usize,
) -> Result<(O, bool), ProviderError> {
    let body = encode(active)?;
    let initial_len = len_of(&body);
    if initial_len <= max_bytes {
        return Ok((body, false));
    }

    if !active.iter().any(|&flag| flag) {
        return Err(ProviderError::TooLarge {
            bytes: initial_len,
            limit: max_bytes,
        });
    }

    active.fill(false);
    let base_bytes = len_of(&encode(active)?);
    active.fill(true);
    if base_bytes > max_bytes {
        return Err(ProviderError::TooLarge {
            bytes: base_bytes,
            limit: max_bytes,
        });
    }

    let max_single_signature = max_bytes - base_bytes;
    while let Some(drop_index) =
        pick_active_drop_index(active, priorities, sizes, max_single_signature)
    {
        active[drop_index] = false;
        let candidate = encode(active)?;
        if len_of(&candidate) <= max_bytes {
            return Ok((candidate, true));
        }
    }

    Err(ProviderError::TooLarge {
        bytes: base_bytes,
        limit: max_bytes,
    })
}

fn pick_active_drop_index(
    active: &[bool],
    priorities: &[u8],
    sizes: &[usize],
    max_single_signature: usize,
) -> Option<usize> {
    // First drop the largest active signature that cannot fit even on its own.
    let mut unfittable: Option<(usize, usize)> = None;
    for index in 0..active.len() {
        if !active[index] {
            continue;
        }
        let size = sizes[index];
        if size > max_single_signature && unfittable.is_none_or(|(_, best)| size >= best) {
            unfittable = Some((index, size));
        }
    }
    if let Some((index, _)) = unfittable {
        return Some(index);
    }

    // Otherwise drop lowest priority tier first, breaking ties by largest size.
    let mut best: Option<(usize, (u8, std::cmp::Reverse<usize>))> = None;
    for index in 0..active.len() {
        if !active[index] {
            continue;
        }
        let key = (priorities[index], std::cmp::Reverse(sizes[index]));
        if best.is_none_or(|(_, best_key)| key <= best_key) {
            best = Some((index, key));
        }
    }
    best.map(|(index, _)| index)
}

fn signature_priority(signature: &SignatureState) -> u8 {
    if signature.signature.is_none() {
        // Changed across base/ours/theirs: highest priority to retain.
        return 2;
    }
    let item = signature.item.as_str();
    if [
        "struct ",
        "enum ",
        "union ",
        "trait ",
        "impl ",
        "class ",
        "interface ",
        "type ",
        "namespace ",
    ]
    .iter()
    .any(|prefix| item.starts_with(prefix))
    {
        1
    } else {
        0
    }
}

pub(super) fn default_http_error(status: StatusCode, raw_body: &str, api_key_env: &str) -> String {
    let mut message = summarize(raw_body);
    if status == StatusCode::UNAUTHORIZED && !api_key_env.is_empty() {
        message = format!("{message} (check {api_key_env})")
            .trim_start()
            .to_owned();
    }
    message
}

pub(super) async fn send_json_request(
    client: &Client,
    endpoint: &Url,
    authorization: Option<&AuthHeader>,
    api_key_env: &str,
    retry: Retry,
    body: Vec<u8>,
    format_error: impl Fn(StatusCode, &str, &str) -> String,
) -> Result<Vec<u8>, ProviderError> {
    let mut attempt = 0;
    loop {
        let mut request = client
            .post(endpoint.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(body.clone());
        if let Some(authorization) = authorization {
            request = request.header(authorization.name.clone(), authorization.value.clone());
        }
        let sent = request.send().await;
        let (error, requested_wait) = match sent {
            Ok(response) if response.status().is_success() => {
                return response
                    .bytes()
                    .await
                    .map(|bytes| bytes.to_vec())
                    .map_err(|error| ProviderError::Transport(error_chain(&error)));
            }
            Ok(response) => {
                let status = response.status();
                let wait = retry_after(response.headers());
                let raw_body = response.text().await.unwrap_or_default();
                let message = format_error(status, &raw_body, api_key_env);
                let error = ProviderError::Http {
                    status: status.as_u16(),
                    message,
                };
                if !is_retryable(status) {
                    return Err(error);
                }
                (error, wait)
            }
            Err(error) if error.is_connect() => {
                (ProviderError::Transport(error_chain(&error)), None)
            }
            Err(error) => return Err(ProviderError::Transport(error_chain(&error))),
        };

        if attempt >= retry.max_retries {
            return Err(error);
        }
        let wait = match requested_wait {
            Some(wait) if wait > retry.max_backoff => return Err(error),
            Some(wait) => wait,
            None => retry.backoff(attempt),
        };
        tokio::time::sleep(wait).await;
        attempt += 1;
    }
}

pub(super) fn config(message: String) -> ProviderError {
    ProviderError::Config(message)
}

pub(super) fn invalid(message: String) -> ProviderError {
    ProviderError::InvalidResponse(message)
}

pub(super) fn trim_model(env_name: &str, model: &str) -> Result<String, ProviderError> {
    let model = model.trim();
    if model.is_empty() {
        return Err(config(format!("{env_name} is empty")));
    }
    Ok(model.to_owned())
}

enum SecretError {
    Empty,
    InvalidByte,
}

fn validate_trimmed_secret_bytes(bytes: &[u8]) -> Result<(), SecretError> {
    if bytes.is_empty() {
        return Err(SecretError::Empty);
    }
    if !bytes.iter().all(u8::is_ascii_graphic) {
        return Err(SecretError::InvalidByte);
    }
    Ok(())
}

fn validate_secret(env_name: &str, api_key: &str) -> Result<String, ProviderError> {
    let key = api_key.trim();
    match validate_trimmed_secret_bytes(key.as_bytes()) {
        Ok(()) => Ok(key.to_owned()),
        Err(SecretError::Empty) => Err(config(format!("{env_name} is empty"))),
        Err(SecretError::InvalidByte) => Err(config(format!(
            "{env_name} must be printable ASCII without spaces"
        ))),
    }
}

pub(super) fn bearer_header(env_name: &str, api_key: &str) -> Result<AuthHeader, ProviderError> {
    let key = validate_secret(env_name, api_key)?;
    let header_text = ["Bearer ", &key].concat();
    let mut value = HeaderValue::try_from(header_text)
        .map_err(|_| config(format!("{env_name} is not a valid header value")))?;
    value.set_sensitive(true);
    Ok(AuthHeader {
        name: header::AUTHORIZATION,
        value,
    })
}

pub(super) fn api_key_header(
    env_name: &str,
    header_name: HeaderName,
    api_key: &str,
) -> Result<AuthHeader, ProviderError> {
    let key = validate_secret(env_name, api_key)?;
    let mut value = HeaderValue::try_from(key)
        .map_err(|_| config(format!("{env_name} is not a valid header value")))?;
    value.set_sensitive(true);
    Ok(AuthHeader {
        name: header_name,
        value,
    })
}

fn install_crypto_provider() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub(super) fn http_client(endpoint: &Url) -> Result<Client, ProviderError> {
    install_crypto_provider();
    let mut client = Client::builder().user_agent(USER_AGENT);
    if is_loopback(endpoint) {
        client = client.no_proxy();
    }
    client.build().map_err(|error| {
        config(format!(
            "cannot create an HTTP client: {}",
            error_chain(&error)
        ))
    })
}

pub(super) fn validate_base_url(
    name: &str,
    display_url: &str,
    candidate: &str,
) -> Result<Url, ProviderError> {
    let url = Url::parse(candidate)
        .map_err(|error| config(format!("{name} is not a valid URL: {error}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(config(format!("{name} must not contain credentials")));
    }
    if url.cannot_be_a_base() || url.query().is_some() || url.fragment().is_some() {
        return Err(config(format!(
            "{name} `{display_url}` must be a plain http(s) address"
        )));
    }
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        _ => {
            return Err(config(format!(
                "{name} `{display_url}` must use https (plain http is allowed only for localhost)"
            )));
        }
    }
    Ok(url)
}

pub(super) fn systemone_endpoint(
    name: &str,
    display_url: &str,
    candidate: &str,
) -> Result<Url, ProviderError> {
    let mut url = validate_base_url(name, display_url, candidate)?;
    let trimmed_path = url.path().trim_end_matches('/');
    let base_path = trimmed_path
        .strip_suffix("/v1/systemone")
        .or_else(|| trimmed_path.strip_suffix("/v1"))
        .unwrap_or(trimmed_path);
    let path = format!("{base_path}/v1/systemone");
    url.set_path(&path);
    Ok(url)
}

pub(super) fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    })
}

fn is_retryable(status: StatusCode) -> bool {
    status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

// TypeSafe sends `retry-after-ms`; `retry-after` is the standard header.
// HTTP dates are ignored in favor of the normal backoff.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let number = |name: &str| -> Option<f64> {
        let value = headers
            .get(name)?
            .to_str()
            .ok()?
            .trim()
            .parse::<f64>()
            .ok()?;
        (value >= 0.0).then_some(value)
    };
    number("retry-after-ms")
        .and_then(|milliseconds| Duration::try_from_secs_f64(milliseconds / 1000.0).ok())
        .or_else(|| {
            number("retry-after").and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        })
}

pub(super) fn summarize(body: &str) -> String {
    let text = body.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(MAX_ERROR_CHARS) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    state: &'a SemanticState,
    questions: Questions,
}

pub(super) fn question_id(index: usize) -> String {
    format!("chunk_{index}")
}

// One Choice question per chunk, keyed `chunk_0`, `chunk_1`, ...
pub(super) struct Questions(pub(super) usize);

impl Serialize for Questions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut questions = serializer.serialize_map(Some(self.0))?;
        for index in 0..self.0 {
            let chunk = format!("chunks[{index}]");
            questions.serialize_entry(
                &question_id(index),
                &Question {
                    kind: "choice",
                    instructions: instructions(&chunk),
                    criteria: Criteria(chunk),
                },
            )?;
        }
        questions.end()
    }
}

#[derive(Serialize)]
struct Question {
    #[serde(rename = "type")]
    kind: &'static str,
    instructions: String,
    criteria: Criteria,
}

// Serialized as a map in `CHOICE_OPTIONS` order.
struct Criteria(String);

impl Serialize for Criteria {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut criteria = serializer.serialize_map(Some(CHOICE_OPTIONS.len()))?;
        for option in CHOICE_OPTIONS {
            criteria.serialize_entry(option.as_str(), &criterion(option, &self.0))?;
        }
        criteria.end()
    }
}

#[derive(Deserialize)]
struct Response {
    model: String,
    answers: BTreeMap<String, ChoiceAnswer>,
}

#[derive(Deserialize)]
pub(super) struct ChoiceAnswer {
    #[serde(rename = "type", default)]
    pub(super) kind: Option<String>,
    pub(super) choice: Option<String>,
    pub(super) confidence: Option<f64>,
    pub(super) probabilities: Option<BTreeMap<String, f64>>,
}

fn decisions(body: &[u8], count: usize) -> Result<Vec<Decision>, ProviderError> {
    let response: Response =
        serde_json::from_slice(body).map_err(|error| invalid(error.to_string()))?;
    decode_choice_answers(&response.model, &response.answers, count, true)
}

pub(super) fn decode_choice_answers(
    model_label: &str,
    answers: &BTreeMap<String, ChoiceAnswer>,
    count: usize,
    require_type: bool,
) -> Result<Vec<Decision>, ProviderError> {
    (0..count)
        .map(|index| decode_choice_answer(model_label, answers, &question_id(index), require_type))
        .collect()
}

fn decode_choice_answer(
    model_label: &str,
    answers: &BTreeMap<String, ChoiceAnswer>,
    id: &str,
    require_type: bool,
) -> Result<Decision, ProviderError> {
    let answer = answers
        .get(id)
        .ok_or_else(|| invalid(format!("answers.{id} is missing")))?;
    let missing = |field: &str| invalid(format!("answers.{id}.{field} is missing"));
    match answer.kind.as_deref() {
        Some("choice") => {}
        Some(other) => {
            return Err(invalid(format!(
                "answers.{id}.type is `{other}`, expected `choice`"
            )));
        }
        None if require_type => return Err(missing("type")),
        None => {}
    }

    let choice = answer.choice.as_deref().ok_or_else(|| missing("choice"))?;
    let action = choice
        .parse::<MergeAction>()
        .map_err(|error| invalid(format!("answers.{id}.choice: {error}")))?;
    let confidence = answer.confidence.ok_or_else(|| missing("confidence"))?;
    let confidence = Confidence::new(confidence)
        .map_err(|error| invalid(format!("answers.{id}.confidence: {error}")))?;

    let probabilities = answer
        .probabilities
        .as_ref()
        .ok_or_else(|| missing("probabilities"))?;
    if probabilities.len() != CHOICE_OPTIONS.len() {
        return Err(invalid(format!(
            "answers.{id}.probabilities must list exactly Manual, TakeOurs, and TakeTheirs"
        )));
    }
    let mut listed = Vec::with_capacity(CHOICE_OPTIONS.len());
    for option in CHOICE_OPTIONS {
        let probability = probabilities
            .get(option.as_str())
            .copied()
            .ok_or_else(|| missing(&format!("probabilities.{option}")))?;
        if !(0.0..=1.0).contains(&probability) {
            return Err(invalid(format!(
                "answers.{id}.probabilities.{option}: {probability} is not between 0 and 1"
            )));
        }
        listed.push(format!("{option} {probability}"));
    }

    let reason = format!(
        "{model_label} chose {action} (probabilities: {})",
        listed.join(", ")
    );
    Ok(Decision::new(action, confidence, reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        merge::{LineMerge, Versions},
        semantic::SemanticMerge,
    };
    use serde_json::{Value, json};
    use std::path::Path;

    const BASE: &str = "fn alpha() -> u32 {\n    1\n}\n\nfn beta() -> u32 {\n    2\n}\n";

    fn state() -> SemanticState {
        let versions = Versions {
            base: BASE.as_bytes().to_vec(),
            ours: BASE
                .replace("1\n", "10\n")
                .replace("2\n", "20\n")
                .into_bytes(),
            theirs: BASE
                .replace("1\n", "11\n")
                .replace("2\n", "22\n")
                .into_bytes(),
        };
        let merge = LineMerge::new(&versions).unwrap();
        SemanticMerge::analyze(Path::new("src/lib.rs"), &merge)
            .semantic_state()
            .unwrap()
            .unwrap()
            .1
    }

    fn answer(choice: &str, confidence: f64, probabilities: [f64; 3]) -> Value {
        json!({
            "type": "choice",
            "choice": choice,
            "confidence": confidence,
            "probabilities": {
                "TakeOurs": probabilities[1],
                "TakeTheirs": probabilities[2],
                "Manual": probabilities[0],
            },
        })
    }

    fn response(answers: &Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "model": "jev-1.13.0",
            "answers": answers,
            "usage": {"input_tokens": 512, "output_tokens": 40},
        }))
        .unwrap()
    }

    #[test]
    fn asks_one_choice_question_per_chunk_about_the_semantic_state() {
        let state = state();

        let (body, trimmed) = encode_request("jev-latest", &state).unwrap();
        let request: Value = serde_json::from_slice(&body).unwrap();

        assert!(!trimmed);
        assert_eq!(request["model"], "jev-latest");
        assert_eq!(request["state"], serde_json::to_value(&state).unwrap());
        assert_eq!(
            request["questions"],
            json!({
                "chunk_0": {
                    "type": "choice",
                    "instructions": "`chunks[0]` is one chunk of whole code items that two \
                                     sides of a merge changed in different ways. Which \
                                     version of it should the merged file contain?",
                    "criteria": {
                        "Manual": criterion(MergeAction::Manual, "chunks[0]"),
                        "TakeOurs": criterion(MergeAction::TakeOurs, "chunks[0]"),
                        "TakeTheirs": criterion(MergeAction::TakeTheirs, "chunks[0]"),
                    },
                },
                "chunk_1": {
                    "type": "choice",
                    "instructions": instructions("chunks[1]"),
                    "criteria": {
                        "Manual": criterion(MergeAction::Manual, "chunks[1]"),
                        "TakeOurs": criterion(MergeAction::TakeOurs, "chunks[1]"),
                        "TakeTheirs": criterion(MergeAction::TakeTheirs, "chunks[1]"),
                    },
                },
            })
        );
        assert_eq!(
            criterion(MergeAction::TakeOurs, "chunks[1]"),
            "`chunks[1].ours` exactly as it is (null means the chunk is removed). It already \
             includes the change made in `chunks[1].theirs` or an equivalent one, so nothing \
             from `chunks[1].theirs` is lost."
        );

        let text = String::from_utf8(body).unwrap();
        let position = |needle: &str| text.find(needle).unwrap();
        assert!(position("\"Manual\":") < position("\"TakeOurs\":"));
        assert!(position("\"TakeOurs\":") < position("\"TakeTheirs\":"));
    }

    #[test]
    fn refuses_requests_over_the_size_limit() {
        let mut state = state();
        state.chunks[0].base.as_mut().unwrap().code = "x".repeat(MAX_REQUEST_BYTES);

        let error = encode_request("jev-latest", &state).unwrap_err();

        assert!(
            matches!(error, ProviderError::TooLarge { bytes, limit: MAX_REQUEST_BYTES } if bytes > MAX_REQUEST_BYTES),
            "{error:?}"
        );
    }

    #[test]
    fn trims_largest_hoisted_signatures_before_rejecting_large_requests() {
        let mut state = state();
        state.signatures = vec![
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

        let (body, trimmed) = encode_request("jev-latest", &state).unwrap();
        assert!(trimmed);
        assert!(body.len() <= MAX_REQUEST_BYTES);
        let encoded: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(encoded["state"]["chunks"].as_array().unwrap().len(), 2);
        assert_eq!(
            encoded["state"]["signatures"],
            json!([{"item": "fn small", "signature": "fn small() -> u32"}])
        );
    }

    #[test]
    fn trims_signatures_by_priority_keeping_changed_then_types_then_functions() {
        let mut state = state();
        let pad = "a".repeat(200);
        state.signatures = vec![
            SignatureState {
                item: "fn helper".to_owned(),
                signature: Some(format!("fn helper() {{ {pad} }}")),
                base: None,
                ours: None,
                theirs: None,
                chunks: vec![0],
            },
            SignatureState {
                item: "struct Stable".to_owned(),
                signature: Some(format!("struct Stable {{ /* {pad} */ }}")),
                base: None,
                ours: None,
                theirs: None,
                chunks: vec![0],
            },
            SignatureState {
                item: "fn changed_fn".to_owned(),
                signature: None,
                base: Some(format!("fn changed_fn(a: u32) {{ /* {pad} */ }}")),
                ours: Some(format!("fn changed_fn(a: i32) {{ /* {pad} */ }}")),
                theirs: Some(format!("fn changed_fn(a: u32) {{ /* {pad} */ }}")),
                chunks: vec![0],
            },
        ];

        let full_len = serde_json::to_vec(&state).unwrap().len();
        let only_changed = {
            let mut s = state.clone();
            s.signatures.retain(|sig| sig.item == "fn changed_fn");
            serde_json::to_vec(&s).unwrap().len()
        };
        let changed_and_type = {
            let mut s = state.clone();
            s.signatures.retain(|sig| sig.item != "fn helper");
            serde_json::to_vec(&s).unwrap().len()
        };
        assert!(changed_and_type < full_len);

        // Allowing changed + type drops only `fn helper`.
        let (encoded, trimmed) = trim_and_encode(&state, changed_and_type, |s| {
            Ok(serde_json::to_vec(s).unwrap())
        })
        .unwrap();
        assert!(trimmed);
        let items: Vec<String> = serde_json::from_slice::<Value>(&encoded).unwrap()["signatures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["item"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(items, ["struct Stable", "fn changed_fn"]);

        // Tighter limit keeps only the changed signature.
        let (encoded, trimmed) =
            trim_and_encode(&state, only_changed, |s| Ok(serde_json::to_vec(s).unwrap())).unwrap();
        assert!(trimmed);
        let items: Vec<String> = serde_json::from_slice::<Value>(&encoded).unwrap()["signatures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["item"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(items, ["fn changed_fn"]);
    }

    #[test]
    fn turns_choice_answers_into_decisions() {
        let body = response(&json!({
            "chunk_0": answer("TakeTheirs", 0.97, [0.01, 0.01, 0.98]),
            "chunk_1": answer("Manual", 0.4, [0.6, 0.3, 0.1]),
        }));

        let decisions = decisions(&body, 2).unwrap();

        assert_eq!(
            decisions,
            [
                Decision::new(
                    MergeAction::TakeTheirs,
                    Confidence::new(0.97).unwrap(),
                    "jev-1.13.0 chose TakeTheirs \
                     (probabilities: Manual 0.01, TakeOurs 0.01, TakeTheirs 0.98)"
                ),
                Decision::new(
                    MergeAction::Manual,
                    Confidence::new(0.4).unwrap(),
                    "jev-1.13.0 chose Manual \
                     (probabilities: Manual 0.6, TakeOurs 0.3, TakeTheirs 0.1)"
                ),
            ]
        );
    }

    #[test]
    fn rejects_answers_that_do_not_fit_the_questions() {
        let valid = answer("TakeOurs", 0.99, [0.0, 0.99, 0.01]);
        let with = |field: &str, value: Value| {
            let mut answer = valid.clone();
            answer[field] = value;
            response(&json!({ "chunk_0": answer }))
        };
        let without = |field: &str| {
            let mut answer = valid.clone();
            answer.as_object_mut().unwrap().remove(field);
            response(&json!({ "chunk_0": answer }))
        };

        for (body, message) in [
            (b"not json".to_vec(), "expected ident at line 1 column 2"),
            (
                serde_json::to_vec(&json!({"answers": {}})).unwrap(),
                "missing field `model` at line 1 column 14",
            ),
            (response(&json!({})), "answers.chunk_0 is missing"),
            (
                response(&json!({"chunk_0": {"type": "noul", "noul": 0.9}})),
                "answers.chunk_0.type is `noul`, expected `choice`",
            ),
            (without("type"), "answers.chunk_0.type is missing"),
            (
                with("choice", json!("TakeBoth")),
                "answers.chunk_0.choice: unknown decision `TakeBoth` \
                 (expected TakeOurs, TakeTheirs, or Manual)",
            ),
            (without("choice"), "answers.chunk_0.choice is missing"),
            (
                with("confidence", json!(1.2)),
                "answers.chunk_0.confidence: confidence 1.2 is not between 0 and 1",
            ),
            (
                without("confidence"),
                "answers.chunk_0.confidence is missing",
            ),
            (
                without("probabilities"),
                "answers.chunk_0.probabilities is missing",
            ),
            (
                with("probabilities", json!({"TakeOurs": 0.5, "TakeTheirs": 0.5})),
                "answers.chunk_0.probabilities must list exactly Manual, TakeOurs, and \
                 TakeTheirs",
            ),
            (
                with(
                    "probabilities",
                    json!({"Manual": 0.0, "TakeOurs": 1.5, "TakeTheirs": 0.0}),
                ),
                "answers.chunk_0.probabilities.TakeOurs: 1.5 is not between 0 and 1",
            ),
            (
                with(
                    "probabilities",
                    json!({"Manual": 0.0, "TakeOurs": 1.0, "Other": 0.0}),
                ),
                "answers.chunk_0.probabilities.TakeTheirs is missing",
            ),
        ] {
            let error = decisions(&body, 1).unwrap_err();
            assert_eq!(
                error,
                ProviderError::InvalidResponse(message.to_owned()),
                "{}",
                String::from_utf8_lossy(&body)
            );
        }
    }

    #[test]
    fn normalizes_systemone_endpoints_and_redacts_debug_credentials() {
        for candidate in [
            "https://api.typesafe.ai",
            "https://api.typesafe.ai/",
            "https://api.typesafe.ai/v1",
            "https://api.typesafe.ai/v1/",
            "https://api.typesafe.ai/v1/systemone",
        ] {
            let endpoint = systemone_endpoint("TYPESAFE_BASE_URL", candidate, candidate).unwrap();
            assert_eq!(endpoint.as_str(), "https://api.typesafe.ai/v1/systemone");
        }

        let endpoint = systemone_endpoint(
            "TYPESAFE_BASE_URL",
            "https://api.typesafe.ai",
            "https://api.typesafe.ai",
        )
        .unwrap();
        let header = bearer_header("TYPESAFE_API_KEY", "ts-secret").unwrap();
        assert!(header.value.is_sensitive());
        let client = SystemOneClient::new(
            endpoint,
            "jev-latest".to_owned(),
            Some(header),
            "TYPESAFE_API_KEY",
        )
        .unwrap();
        let debug = format!("{client:?}");
        assert!(debug.contains("[REDACTED]"), "{debug}");
        assert!(!debug.contains("ts-secret"), "{debug}");
    }

    #[test]
    fn honors_short_retry_after_headers() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            pairs
                .iter()
                .map(|(name, value)| {
                    (
                        header::HeaderName::from_static(name),
                        HeaderValue::from_static(value),
                    )
                })
                .collect::<HeaderMap>()
        };

        assert_eq!(
            retry_after(&headers(&[
                ("retry-after-ms", "1500"),
                ("retry-after", "9")
            ])),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(
            retry_after(&headers(&[("retry-after", "3")])),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            retry_after(&headers(&[(
                "retry-after",
                "Wed, 21 Oct 2026 07:28:00 GMT"
            )])),
            None
        );
        assert_eq!(retry_after(&headers(&[("retry-after", "-1")])), None);
        assert_eq!(retry_after(&headers(&[("retry-after", "1e400")])), None);
        assert_eq!(retry_after(&headers(&[])), None);

        let retry = Retry::default();
        assert_eq!(retry.backoff(0), Duration::from_millis(250));
        assert_eq!(retry.backoff(1), Duration::from_millis(500));
        assert_eq!(retry.backoff(10), Duration::from_secs(2));
    }

    #[test]
    fn summarizes_error_bodies_on_one_line() {
        assert_eq!(
            summarize("{\n  \"detail\": \"bad\"\n}"),
            "{ \"detail\": \"bad\" }"
        );
        let long = "x".repeat(MAX_ERROR_CHARS + 1);
        assert_eq!(summarize(&long), format!("{}...", &long[..MAX_ERROR_CHARS]));
    }
}

#[cfg(kani)]
mod verification {
    use super::*;

    #[kani::proof]
    #[kani::unwind(6)]
    fn prove_pick_drop_index_priority_and_unfittable_rules() {
        let len: usize = kani::any();
        kani::assume((1..=4).contains(&len));

        let mut priorities = [0u8; 4];
        let mut sizes = [0usize; 4];
        let all_active = [true; 4];
        for i in 0..len {
            let priority: u8 = kani::any();
            kani::assume(priority <= 2);
            priorities[i] = priority;
            sizes[i] = kani::any();
        }
        let max_single: usize = kani::any();

        let index = pick_active_drop_index(
            &all_active[..len],
            &priorities[..len],
            &sizes[..len],
            max_single,
        )
        .unwrap();
        assert!(index < len);

        let any_unfittable = sizes[..len].iter().any(|&size| size > max_single);
        if any_unfittable {
            assert!(sizes[index] > max_single);
            for &size in &sizes[..len] {
                assert!(sizes[index] >= size);
            }
        } else {
            for i in 0..len {
                assert!(priorities[index] <= priorities[i]);
                if priorities[i] == priorities[index] {
                    assert!(sizes[index] >= sizes[i]);
                }
            }
        }
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn prove_trim_and_encode_budget_and_trimmed_flag() {
        let sig_count: usize = kani::any();
        kani::assume(sig_count <= 3);

        let mut priorities = [0u8; 3];
        let mut sizes = [0usize; 3];
        let mut initial_sig_bytes = 0usize;
        for i in 0..sig_count {
            let priority: u8 = kani::any();
            let size: usize = kani::any();
            kani::assume(priority <= 2 && (1..=32).contains(&size));
            priorities[i] = priority;
            sizes[i] = size;
            initial_sig_bytes += size;
        }

        let base_bytes: usize = kani::any();
        let max_bytes: usize = kani::any();
        kani::assume((1..=64).contains(&base_bytes) && (1..=96).contains(&max_bytes));

        let mut active = [true; 3];
        let initial_total = base_bytes + initial_sig_bytes;
        let result = trim_active_signatures(
            &priorities[..sig_count],
            &sizes[..sig_count],
            max_bytes,
            &mut active[..sig_count],
            |mask| {
                let mut sig_total = 0usize;
                for i in 0..3 {
                    if i < mask.len() && mask[i] {
                        sig_total += sizes[i];
                    }
                }
                Ok(base_bytes + sig_total)
            },
            |&len| len,
        );

        if base_bytes > max_bytes {
            assert_eq!(
                result,
                Err(ProviderError::TooLarge {
                    bytes: base_bytes,
                    limit: max_bytes,
                })
            );
        } else {
            let (total_bytes, trimmed) = result.unwrap();
            assert!(total_bytes <= max_bytes);
            assert_eq!(trimmed, initial_total > max_bytes);
            if !trimmed {
                for &flag in &active[..sig_count] {
                    assert!(flag);
                }
            }
        }
    }

    #[kani::proof]
    fn prove_retry_backoff_bounded_and_monotonic() {
        let initial_ms: u64 = kani::any();
        let max_ms: u64 = kani::any();
        kani::assume(initial_ms <= max_ms && max_ms <= 60_000);
        let retry = Retry {
            max_retries: 2,
            initial_backoff: Duration::from_millis(initial_ms),
            max_backoff: Duration::from_millis(max_ms),
        };
        let attempt: u32 = kani::any();
        let wait = retry.backoff(attempt);
        assert!(retry.initial_backoff <= wait && wait <= retry.max_backoff);
        if attempt < u32::MAX {
            assert!(wait <= retry.backoff(attempt + 1));
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn prove_validate_secret_blocks_whitespace_and_control_chars() {
        let len: usize = kani::any();
        kani::assume(len <= 4);
        let bytes: [u8; 4] = kani::any();
        let slice = &bytes[..len];
        match validate_trimmed_secret_bytes(slice) {
            Ok(()) => {
                assert!(!slice.is_empty());
                assert!(slice.iter().all(|byte| byte.is_ascii_graphic()));
            }
            Err(SecretError::Empty) => {
                assert!(slice.is_empty());
            }
            Err(SecretError::InvalidByte) => {
                assert!(slice.iter().any(|byte| !byte.is_ascii_graphic()));
            }
        }
    }
}
