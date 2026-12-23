# Environment Variables

CLI flags always take precedence over environment variables. Empty or whitespace-only optional variables are treated as unset or default rather than causing parse errors.

## General Driver Settings (`WELD_*`)

| Variable | CLI Flag | Default | Validation / Notes |
|----------|----------|---------|--------------------|
| `WELD_PROVIDER` | `--provider` | `manual` | Non-empty; matched ASCII case-insensitively. |
| `WELD_TIMEOUT` | `--timeout` | `10` | Number of seconds in `(0, 3600]`. |
| `WELD_THRESHOLD` | `--threshold` | `0.95` | Float in `(0, 1]`. Strictly greater required to auto-resolve. |
| `WELD_NO_CACHE` | `--no-cache` | `false` | Boolean (`""`, `0`, `false`, `no`, `off` vs `1`, `true`, `yes`, `on`). |
| `WELD_DRY_RUN` | `--dry-run` | `false` | Boolean (same rules as `WELD_NO_CACHE`). |
| `WELD_LOG_PATH` | `--log-path` | `.git-weld.log` | Relative to working directory or absolute path. |
| `WELD_LOG_MAX_BYTES` | `--log-max-bytes` | `10485760` | Unsigned integer bytes (`0` disables rotation; empty uses default). |
| `WELD_MOCK_DECISION` | | Required for `mock` | One JSON `Decision` object or an array with one per decidable chunk. |

## Google Gemini Decisions (`GEMINI_*`)

| Variable | Required | Default | Validation / Notes |
|----------|----------|---------|--------------------|
| `GEMINI_API_KEY` | Yes | | Printable ASCII without spaces; sent as `x-goog-api-key`. |
| `GEMINI_DECISION_MODEL` | No | `gemini-decision-2` | Non-empty after trimming. |
| `GEMINI_BASE_URL` | No | `https://generativelanguage.googleapis.com` | HTTPS remotely; HTTP loopback only; no userinfo/query/fragment. |

## Cloudflare Workers AI Clef (`CLOUDFLARE_*`)

| Variable | Required | Default | Validation / Notes |
|----------|----------|---------|--------------------|
| `CLOUDFLARE_API_TOKEN` | Yes | | Printable ASCII without spaces; sent as Bearer token. |
| `CLOUDFLARE_ACCOUNT_ID` | Yes | | Only ASCII letters, digits, hyphens, or underscores. |
| `CLOUDFLARE_CLEF_MODEL` | No | `@cf/cloudflare/clef-2` | Non-empty; no `..`, `?`, `#`, or ASCII whitespace. |
| `CLOUDFLARE_BASE_URL` | No | `https://api.cloudflare.com` | HTTPS remotely; HTTP loopback only; no userinfo/query/fragment. |

## TypeSafe AI Jev (`TYPESAFE_*`)

| Variable | Required | Default | Validation / Notes |
|----------|----------|---------|--------------------|
| `TYPESAFE_API_KEY` | Yes | | Printable ASCII without spaces; sent as Bearer token. |
| `TYPESAFE_DEFAULT_MODEL` | No | `jev-latest` | Non-empty after trimming. |
| `TYPESAFE_BASE_URL` | No | `https://api.typesafe.ai` | HTTPS remotely; HTTP loopback only; no userinfo/query/fragment. |

## Ollama (`OLLAMA_*`)

| Variable | Required | Default | Validation / Notes |
|----------|----------|---------|--------------------|
| `OLLAMA_MODEL` | Yes | | Non-empty after trimming (for example, `kev:0.8b-bf16`). |
| `OLLAMA_HOST` | No | `http://127.0.0.1:11434` | Full URL or bare `host`/`host:port` (defaults to port `11434`). HTTPS required remotely. |
| `OLLAMA_API_KEY` | No | | Optional printable ASCII Bearer token without spaces. |

## OpenAI-Compatible (`OPENAI_*`)

| Variable | Required | Default | Validation / Notes |
|----------|----------|---------|--------------------|
| `OPENAI_API_KEY` | Remote only | | Printable ASCII Bearer token; optional on loopback. |
| `OPENAI_MODEL` | No | `gpt-4.1-mini` | Non-empty after trimming. |
| `OPENAI_BASE_URL` | No | `https://api.openai.com` | HTTPS remotely; HTTP loopback only; no userinfo/query/fragment. |
