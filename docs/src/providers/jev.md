# TypeSafe AI Jev (`jev`)

The `jev` provider calls TypeSafe AI's [Jev](https://docs.typesafe.ai) System One model over `POST /v1/systemone` through the shared `SystemOneClient`.

## Settings

The environment variable names match TypeSafe AI's own SDKs:

| Environment Variable | Required | Default | Notes |
|----------------------|----------|---------|-------|
| `TYPESAFE_API_KEY` | Yes | | Sent as `Authorization: Bearer <key>` (marked sensitive and redacted in debug output). Must be printable ASCII without spaces. |
| `TYPESAFE_DEFAULT_MODEL` | No | `jev-latest` | Configured model (for example, `jev-latest` or a pinned version like `jev-1.13.0`). Empty/whitespace uses default. |
| `TYPESAFE_BASE_URL` | No | `https://api.typesafe.ai` | Base URL. Trailing `/v1` or `/v1/systemone` suffixes are normalized cleanly. HTTPS required for remote hosts; plain HTTP allowed only for loopback. |

## Limits and Wire Details

- **Request limit:** `128 KiB` serialized JSON payload (roughly 32k tokens), with priority-based hoisted signature trimming when exceeded.
- **Protocol:** Sends the `SemanticState` JSON plus one `choice` question per chunk (`chunk_0`, `chunk_1`, ...), with criteria ordered `Manual`, `TakeOurs`, `TakeTheirs`.
- **Response:** Requires `type: "choice"`, `choice`, `confidence`, and exact `probabilities` for `Manual`, `TakeOurs`, and `TakeTheirs`. The answering model name from the response appears in `reason`.
- **Cache key:** `jev:<configured_model>:systemone-choice-v1`. Because the default `jev-latest` alias can move over time, cache entries expire after 30 days.
- **Error messages:** Appends `(check TYPESAFE_API_KEY)` on HTTP `401`.

## Setup and Verification

```sh
git-weld init --provider jev
export TYPESAFE_API_KEY="your-typesafe-api-key"
git-weld doctor --provider jev --live
```

## Privacy Note

With `jev`, the code of every conflicting chunk and its same-file hoisted signatures leaves your machine. Review TypeSafe AI's data-handling terms before enabling it on private code.
