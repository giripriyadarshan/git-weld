# Cloudflare Workers AI Clef (`clef`)

The `clef` provider sends all uncached decidable chunks of a file in one request to Cloudflare Workers AI's Clef decision models (`POST /client/v4/accounts/<account_id>/ai/run/<model>`).

## Settings

| Environment Variable | Required | Default | Notes |
|----------------------|----------|---------|-------|
| `CLOUDFLARE_API_TOKEN` | Yes | | Sent as `Authorization: Bearer <token>` (marked sensitive and redacted in debug output). Must be printable ASCII without spaces. |
| `CLOUDFLARE_ACCOUNT_ID` | Yes | | Cloudflare account ID. Must contain only ASCII letters, digits, hyphens, or underscores. |
| `CLOUDFLARE_CLEF_MODEL` | No | `@cf/cloudflare/clef-2` | Configured model (for example, `@cf/cloudflare/clef-2`, `@cf/cloudflare/clef`, or `@cf/cloudflare/clef-flash`). Cannot contain `..`, `?`, `#`, or ASCII whitespace. |
| `CLOUDFLARE_BASE_URL` | No | `https://api.cloudflare.com` | Base URL. Trailing `/client/v4` is normalized cleanly. HTTPS required for remote hosts; plain HTTP allowed only for loopback. |

## Limits and Wire Details

- **Request limit:** `128 KiB` serialized JSON payload (with priority-based hoisted signature trimming if exceeded).
- **Chunk limit:** Up to `64` chunks per request. Exceeding 64 chunks fails cleanly with `ProviderError::TooManyChunks` and falls back to manual resolution.
- **Model field:** Sends only the trailing model slug (for example, `clef-2`) in the request JSON `model` field while keeping the full configured path (for example, `@cf/cloudflare/clef-2`) in the URL and cache key.
- **Response formats:** Accepts both Cloudflare's wrapped envelope (`{"success": true, "result": {...}}`) and direct payloads (`{"answers": {...}}`). A `success: false` response surfaces Cloudflare's error messages as `ProviderError::InvalidResponse`.
- **Cache key:** `clef:<configured_model>:clef-choice-v1`.
- **Error messages:** Extracts `errors[].message` from Cloudflare JSON errors and appends `(check CLOUDFLARE_API_TOKEN)` on HTTP `401` or `403`.

## Setup and Verification

```sh
git-weld init --provider clef
export CLOUDFLARE_API_TOKEN="your-cloudflare-token"
export CLOUDFLARE_ACCOUNT_ID="your-account-id"
git-weld doctor --provider clef --live
```

## Privacy Note

With `clef`, the code of every conflicting chunk and its same-file hoisted signatures is sent to Cloudflare Workers AI. Review Cloudflare's data-handling terms before using it on private repositories.
