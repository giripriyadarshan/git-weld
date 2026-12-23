# Security, Privacy, and Network Behavior

Because merge drivers inspect source code during repository operations, `git-weld` applies strict boundaries around what data leaves your machine, how credentials are handled, and how files are written.

## What Leaves Your Machine

When using a remote provider (`gemini`, `clef`, `jev`, `openai`, or a remote `ollama` host), `git-weld` sends only:

- The logical file path (`%P`) and detected language.
- Each uncached **chunk** that still has a conflict after line merging (`base`, `ours`, and `theirs` slices plus unified diffs from `base`).
- Same-file **hoisted signatures** referenced by those chunks (declaration headers and member signatures one level deep, without executable bodies).

What is **never** sent:

- Files without conflicts.
- Files with unsupported extensions or syntax errors.
- Unrelated items in the conflicted file that are not referenced by any conflicting chunk.
- Other files in the repository (see [ADR-0001](../architecture/adr-0001.md)).
- Git commit messages, commit hashes, or branch names.

Before sending private code to any cloud API, review that provider's data-handling and retention terms (for example, free vs paid or enterprise tiers).

### Keeping Everything Local

To keep all code strictly on your machine, use one of:

- `manual` (no model calls at all).
- `ollama` pointing at loopback (`http://127.0.0.1:11434`, `localhost`, or `::1`).
- `openai` pointing at a loopback OpenAI-compatible server.

## Endpoint and Transport Security

All HTTP providers enforce these URL checks in `provider/http.rs`:

- **HTTPS required for remote hosts.** Plain `http://` is rejected unless the host is loopback (`localhost`, `127.0.0.0/8`, or `::1`).
- **No embedded credentials, query strings, or fragments.** URLs such as `https://user:pass@example.com` or `https://example.com/?key=1` are rejected before any request is built.
- **No proxy leak for loopback.** Loopback clients set `no_proxy()` so local traffic stays on loopback even when proxy environment variables are configured.

## Credential Hygiene

- **Keep API keys out of `.git/config`.** Pass keys through environment variables rather than embedding them in `merge.git-weld.driver`.
- **Sensitive headers.** Authorization and API key headers call `HeaderValue::set_sensitive(true)` so HTTP diagnostics never print them.
- **Redacted `Debug` formatting.** Every provider holding a credential implements `fmt::Debug` manually and prints `"[REDACTED]"` instead of secret values.
- **Input validation.** Keys are trimmed and checked to be non-empty printable ASCII without spaces before sending.

## Local Storage Safety

- **Hash-only decision cache.** `<git-common-dir>/git-weld/cache` stores only SHA-256 keys, actions, confidences, reasons, and timestamps: never source code (see [ADR-0002](../architecture/adr-0002.md)).
- **Atomic file writes.** Merged output replaces `%A` via `NamedTempFile` in the target directory while preserving the original file permissions. On driver errors (exit code `2`), `%A` is left untouched.
- **Symlink-safe decision log.** Writing or rotating `.git-weld.log` refuses to follow symbolic links, preventing writes to unintended paths.
- **No `unsafe` Rust.** The workspace sets `unsafe_code = "forbid"` in `Cargo.toml`.
