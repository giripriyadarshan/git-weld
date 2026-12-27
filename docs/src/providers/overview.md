# Provider Overview and Selection

`git-weld` is model-agnostic. Every backend implements the `SystemOneProvider` trait and returns the exact same `Decision` shape (`TakeOurs`, `TakeTheirs`, or `Manual`, plus a `confidence` in `[0, 1]` and a `reason`).

## Comparison Table

| Provider | Protocol / Endpoint | Request Limit | Confidence | Data Locality | Cache Key Pattern | Required Settings |
|----------|---------------------|---------------|------------|---------------|-------------------|-------------------|
| `manual` | Built-in no-op | None | N/A | Local (no calls) | Not cached | None |
| `gemini` | `POST /v1beta/decisions` | `512 KiB`, max 1,000 chunks | Calibrated | Remote (Google) | `gemini:<model>:gemini-choice-v2` | `GEMINI_API_KEY` |
| `clef` | `POST /client/v4/accounts/<id>/ai/run/<model>` | `128 KiB`, max 64 chunks | Calibrated | Remote (Cloudflare) | `clef:<model>:clef-choice-v1` | `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID` |
| `jev` | `POST /v1/systemone` (`SystemOneClient`) | `128 KiB` | Calibrated | Remote (TypeSafe AI) | `jev:<model>:systemone-choice-v1` | `TYPESAFE_API_KEY` |
| `ollama` | `POST /v1/systemone` (`SystemOneClient`) | `128 KiB` | Calibrated (model-dependent) | Local (loopback) or self-hosted remote | `ollama:<model>:systemone-choice-v1` | `OLLAMA_MODEL` |
| `openai` | `POST /v1/chat/completions` (strict JSON Schema) | `256 KiB` | Self-assessed | Remote or loopback compatible server | `openai:<model>:openai-schema-v1` | `OPENAI_API_KEY` (remote only) |
| `mock` | Reads `WELD_MOCK_DECISION` | None | Fixture | Local (offline) | Not cached | `WELD_MOCK_DECISION` |

See each provider's dedicated page for full settings, defaults, URL normalization, and `git-weld doctor --live` verification:

- [Manual and Mock](manual-and-mock.md)
- [Google Gemini Decisions](gemini.md)
- [Cloudflare Workers AI Clef](clef.md)
- [TypeSafe AI Jev](jev.md)
- [Ollama (Local and Self-Hosted)](ollama.md)
- [OpenAI-Compatible Endpoints](openai.md)
- [Security, Privacy, and Network Behavior](security-and-privacy.md)

## Provider Selection and Precedence

Select a provider with `--provider <NAME>` or `WELD_PROVIDER`:

1. `--provider` CLI flag (highest precedence).
2. `WELD_PROVIDER` environment variable.
3. Built-in default: `manual` (no model is consulted).

Provider names are matched ignoring ASCII case (`JEV`, `jev`, and `Jev` are identical). An unknown provider name reports the list of accepted names and leaves conflict markers for manual resolution (exit code `1`).

## Timeouts and Retries

- **Timeout:** `--timeout` or `WELD_TIMEOUT` sets the total wall-clock time allowed for evaluating a file (default `10` seconds, valid range `(0, 3600]`).
- **Retries:** HTTP providers (`gemini`, `clef`, `jev`, `ollama`, and `openai`) retry transient failures up to **2 times**:
  - Retryable HTTP statuses: `408 Request Timeout`, `429 Too Many Requests`, and `5xx` server errors (including `529 Overloaded`).
  - Retryable transport errors: connection failures (`error.is_connect()`).
  - Exponential backoff starts at `250 ms` and doubles up to a `2 s` cap.
  - `retry-after-ms` and numeric `retry-after` headers are honored. If the server asks to wait longer than `2 s`, retrying stops immediately and falls back to manual resolution.

## Option Ordering and Tie-Breaking

When sending Choice questions over `/v1/systemone` (`jev`, `ollama`), `git-weld` sends criteria in the order `Manual`, `TakeOurs`, `TakeTheirs` so any tie-breaking bias favors the safe `Manual` decision. Google Gemini sorts choice keys in UTF-8 byte order, where `Manual` naturally precedes `TakeOurs` and `TakeTheirs`.

## Request Size Limits and Signature Trimming

All HTTP providers send every uncached decidable chunk of a file in a single request. If hoisted signatures push the request past the provider's byte limit, `git-weld` drops signatures in priority order (un-fittable signatures first, unchanged non-type items next, unchanged types/containers next, changed signatures last; ties broken by largest size) and marks the evaluation as `trimmed: true` so the decision is never stored in the cache.
