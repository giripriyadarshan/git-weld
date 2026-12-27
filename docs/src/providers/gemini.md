# Google Gemini Decisions (`gemini`)

The `gemini` provider evaluates all uncached decidable chunks of a file in a single request to Google's Gemini Decisions API (`POST /v1beta/decisions`).

## Settings

| Environment Variable | Required | Default | Notes |
|----------------------|----------|---------|-------|
| `GEMINI_API_KEY` | Yes | | Sent in the `x-goog-api-key` header (marked sensitive and redacted in debug output). Must be printable ASCII without spaces. |
| `GEMINI_DECISION_MODEL` | No | `gemini-decision-2` | Configured model (for example, `gemini-decision-2` or `gemini-decision-1`). Empty/whitespace uses default. |
| `GEMINI_BASE_URL` | No | `https://generativelanguage.googleapis.com` | Base URL. Trailing `/v1beta` or `/v1beta/decisions` suffixes are normalized cleanly. HTTPS required for remote hosts; plain HTTP allowed only for loopback. |

## Limits and Wire Details

- **Request limit:** `512 KiB` serialized JSON payload (with priority-based hoisted signature trimming if exceeded).
- **Input format:** Serializes `SemanticState` as a JSON string in `input` to match the `/v1beta/decisions` string/array input format.
- **Chunk limit:** Up to `1,000` chunks per request. Exceeding 1,000 chunks fails cleanly with `ProviderError::TooManyChunks` and falls back to manual resolution.
- **Choice ordering:** Gemini sorts choice keys in UTF-8 byte order, so `Manual` naturally precedes `TakeOurs` and `TakeTheirs` on tie-breaks.
- **Answering model:** Taken from `model` or `modelVersion` in the response, falling back to the configured model if omitted.
- **Cache key:** `gemini:<configured_model>:gemini-choice-v2`.
- **Error messages:** Extracts Google's `error.status` and `error.message` envelope and appends `(check GEMINI_API_KEY)` on HTTP `401` or `403`.

## Setup and Verification

```sh
git-weld init --provider gemini
export GEMINI_API_KEY="your-gemini-api-key"
git-weld doctor --provider gemini --live
```

## Privacy Note

With `gemini`, the code of every conflicting chunk and its same-file hoisted signatures leaves your machine. Review Google's data-handling terms (for example, Google AI Studio free vs paid or Cloud tiers) before enabling it on private repositories.
