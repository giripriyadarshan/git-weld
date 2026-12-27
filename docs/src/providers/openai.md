# OpenAI-Compatible Endpoints (`openai`)

The `openai` provider calls any OpenAI-compatible `POST /v1/chat/completions` endpoint using strict structured JSON output (`response_format` with `json_schema` derived from `Decision::json_schema()`). It sends `temperature: 0.0` for standard models and omits `temperature` for model prefixes `o1`, `o3`, `o4`, and `gpt-5` (case-insensitive).

> **Important:** Generative chat models report **self-assessed confidence**, not calibrated System One probabilities. Always benchmark with [`git-weld eval`](../guide/eval.md) and start in [`--dry-run` mode](../guide/threshold-and-dry-run.md) before allowing auto-resolution with `openai`.

## Settings

| Environment Variable | Required | Default | Notes |
|----------------------|----------|---------|-------|
| `OPENAI_API_KEY` | Remote only | | Sent as `Authorization: Bearer <key>` (marked sensitive and redacted in debug output). Optional when `OPENAI_BASE_URL` points to a loopback host. |
| `OPENAI_MODEL` | No | `gpt-4.1-mini` | Configured model identifier. |
| `OPENAI_BASE_URL` | No | `https://api.openai.com` | Base URL. Trailing `/v1` or `/v1/chat/completions` suffixes are normalized cleanly. HTTPS required for remote hosts; plain HTTP allowed only for loopback. |

## Limits and Wire Details

- **Request limit:** `256 KiB` serialized JSON payload, with priority-based hoisted signature trimming when exceeded.
- **Input format:** Sends the plain-text display format of `SemanticState` as the user message with a conservative system prompt defining `TakeOurs`, `TakeTheirs`, and `Manual`.
- **Output validation:** Strips `minimum` and `maximum` from `properties.confidence` in the strict JSON Schema sent to the API (OpenAI strict mode rejects numeric bounds) while still enforcing `0` to `1` during client-side deserialization. Requires a non-refusal JSON object matching `{"decisions": [Decision, ...]}` whose length matches the number of uncached decidable chunks. Refusals, malformed JSON, extra fields, or count mismatches fall back to manual resolution.
- **Cache key:** `openai:<configured_model>:openai-schema-v1`.
- **Error messages:** Extracts `error.message` from OpenAI JSON error envelopes and appends `(check OPENAI_API_KEY)` on HTTP `401`.

## Setup and Verification

### OpenAI API

```sh
git-weld init --provider openai
export OPENAI_API_KEY="your-openai-api-key"
export OPENAI_MODEL="gpt-4.1-mini"
git-weld doctor --provider openai --live
```

### Local OpenAI-Compatible Server (No API Key Required)

```sh
git-weld init --provider openai
export OPENAI_BASE_URL="http://127.0.0.1:8080/v1"
export OPENAI_MODEL="local-model"
git-weld doctor --provider openai --live
```

## Privacy Note

With a remote `OPENAI_BASE_URL`, conflicting chunks and their same-file hoisted signatures leave your machine. Loopback servers keep all code local.
