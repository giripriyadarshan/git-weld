# Ollama (Local and Self-Hosted)

The `ollama` provider evaluates conflicts through a System One model served by [Ollama](https://ollama.com) (`kev`, `laya`, `clef`, and compatible models) using Ollama's `POST /v1/systemone` endpoint via the shared `SystemOneClient`.

## Settings

| Environment Variable | Required | Default | Notes |
|----------------------|----------|---------|-------|
| `OLLAMA_MODEL` | Yes | | Configured model tag (for example, `kev:0.8b-bf16`, `laya:latest`, or `clef-flash:latest`). |
| `OLLAMA_HOST` | No | `http://127.0.0.1:11434` | Full `http(s)://` URL or bare `host` / `host:port` (defaults to port `11434` when omitted). Trailing `/v1` or `/v1/systemone` suffixes are normalized cleanly. |
| `OLLAMA_API_KEY` | No | | Optional `Authorization: Bearer <key>` header (marked sensitive and redacted in debug output). Useful for authenticated remote Ollama proxies. |

## Loopback vs Remote Host Rules

- **Local loopback (`localhost`, `127.0.0.0/8`, `::1`):** Plain `http://` is permitted, and `git-weld` disables HTTP proxies (`no_proxy`) so requests reach the local daemon directly even when `HTTP_PROXY`/`HTTPS_PROXY` are set.
- **Remote hosts:** `https://` is required. Plain `http://` (including bare remote hostnames like `ollama.example.com:11434`) is rejected.

## Limits and Wire Details

- **Request limit:** `128 KiB` serialized JSON payload, with priority-based hoisted signature trimming when exceeded.
- **Protocol:** Identical `/v1/systemone` request/response format as `jev`: sends `SemanticState` JSON plus one `choice` question per chunk with criteria ordered `Manual`, `TakeOurs`, `TakeTheirs`.
- **Cache key:** `ollama:<configured_model>:systemone-choice-v1`.
- **Timeouts:** Local models running on CPU can take longer than the default `10` seconds. Increase `--timeout` or `WELD_TIMEOUT` (up to `3600` seconds) if needed.

## Setup and Verification

1. Start Ollama and pull a System One model:
   ```sh
   ollama pull kev:0.8b-bf16
   ```
2. Initialize the repository and export `OLLAMA_MODEL`:
   ```sh
   git-weld init --provider ollama
   export OLLAMA_MODEL="kev:0.8b-bf16"
   ```
3. Verify connectivity with a live probe:
   ```sh
   git-weld doctor --provider ollama --live
   ```

## Privacy Note

When `OLLAMA_HOST` points to loopback (`127.0.0.1`, `localhost`, or `::1`), no code leaves your machine. When `OLLAMA_HOST` points to a remote server, conflicting chunks and hoisted signatures are sent over HTTPS to that host.
