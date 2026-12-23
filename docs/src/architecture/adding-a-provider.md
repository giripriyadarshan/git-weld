# Adding a Provider

`git-weld` talks to models through the `SystemOneProvider` trait in `crates/git-weld/src/provider.rs`. A provider receives a `SemanticState` containing all uncached decidable chunks of one file and returns one `Decision` per chunk. Everything else (line merge, chunk widening, signature hoisting, confidence gating, stitching, syntax verification, rollback, atomic output, and logging) is handled by `git_weld::run_driver` and `SemanticMerge`.

This guide walks through adding a fictional provider named `acme`.

## 1. Implement `SystemOneProvider`

Create `crates/git-weld/src/provider/acme.rs`:

```rust,ignore
use super::{Env, Evaluation, ProviderError, SystemOneProvider};
use crate::state::SemanticState;
use async_trait::async_trait;

pub struct AcmeProvider {
    // HTTP client, endpoint, credentials, configured model, ...
}

impl AcmeProvider {
    pub const NAME: &str = "acme";

    /// Reads provider settings strictly through `env`.
    pub fn from_env(env: Env) -> Result<Self, ProviderError> {
        let api_key = env("ACME_API_KEY")
            .ok_or_else(|| ProviderError::Config("ACME_API_KEY is not set".to_owned()))?;
        todo!("validate settings and build client with {api_key}")
    }
}

#[async_trait]
impl SystemOneProvider for AcmeProvider {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn cache_key(&self) -> Option<String> {
        Some(format!("{}:{}:acme-v1", Self::NAME, self.model))
    }

    async fn evaluate(&self, state: &SemanticState) -> Result<Evaluation, ProviderError> {
        todo!("evaluate all {} chunks and return one decision each", state.chunks.len())
    }
}
```

Key rules to follow:

- **One decision per chunk, in order.** `provider::evaluate` enforces the exact count and wraps your call with `--timeout`; do not add a separate overall timeout.
- **Batch all chunks together.** Send every chunk in a single HTTP request when supported (see `SystemOneClient` in `crates/git-weld/src/provider/http.rs`, or `gemini.rs`, `clef.rs`, and `openai.rs`). Otherwise query concurrently so chunks share one deadline.
- **Preserve decision semantics.** `TakeOurs` means `ours` exactly as written already preserves `theirs` or an equivalent change; `TakeTheirs` mirrors it; `Manual` means neither side alone is safe.
- **Never guess or repair invalid output.** Generative backends can constrain output with `Decision::json_schema()`. Return `ProviderError::InvalidResponse` when output violates the schema.
- **Opt into the decision cache carefully.** Return `Some("<name>:<configured_model>:<prompt_revision>")` from `cache_key()` and return `Evaluation::trimmed(decisions)` whenever hoisted signatures were trimmed to fit a request limit so `provider::evaluate_with_cache` never caches trimmed answers.
- **Protect credentials and endpoints.** Read configuration only through `env` (never `std::env::var`), mark auth headers with `HeaderValue::set_sensitive(true)`, implement `fmt::Debug` manually with `"[REDACTED]"`, and enforce HTTPS for remote hosts (plain HTTP allowed only for loopback).

## 2. Register the Provider

In `crates/git-weld/src/provider.rs`:

1. Add `mod acme;` and `pub use acme::AcmeProvider;`.
2. Add `AcmeProvider::NAME` to `PROVIDERS` in alphabetical order.
3. Add a case-insensitive branch in `load`:
   ```rust,ignore
   } else if name.eq_ignore_ascii_case(AcmeProvider::NAME) {
       boxed(AcmeProvider::NAME, AcmeProvider::from_env(env))
   ```
4. Update the provider registration tests in `provider.rs`, expected provider lists in `tests/merge_driver.rs`, and add the provider's env var prefix (like `ACME_*`) to `SETTINGS` so ambient variables are scrubbed in tests.

## 3. Test Offline

Tests must never reach the network or require live API keys:

- Add unit tests inside `crates/git-weld/src/provider/acme.rs` covering configuration validation, debug redaction, request encoding, trimming, and response decoding/error handling.
- Add HTTP behavior tests using the scripted local server in `crates/git-weld/tests/support/mod.rs` (see `tests/jev_provider.rs` and `tests/providers.rs`).
- Verify end-to-end driver integration via `tests/merge_driver.rs`.

## 4. Document and Verify

1. Add a row to the Providers table in `README.md`.
2. Add a page under `docs/src/providers/` and link it in `docs/src/SUMMARY.md`, `docs/src/providers/overview.md`, and `docs/src/reference/environment-variables.md`.
3. Note clearly what code leaves the machine when using a remote host.
4. Run all verification checks:
   ```sh
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   cargo audit --deny warnings
   mdbook build docs
   ```
