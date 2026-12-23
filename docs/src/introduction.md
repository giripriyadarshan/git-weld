# Introduction

`git-weld` is a model-agnostic semantic Git merge driver written in Rust. When Git encounters overlapping edits in a three-way merge, `git-weld` isolates each remaining conflict into syntax-aware chunks of whole code items, gathers signatures of referenced items from the same file, and asks a configured System One decision model (or an OpenAI-compatible structured-output endpoint) whether either side alone already preserves both changes.

## Why a Decision Model Instead of Code Generation?

Generative merge tools rewrite code to combine both sides. While convenient, rewritten code can silently introduce subtle logic bugs, alter formatting, drop error checks, or invent APIs that never existed on either side.

`git-weld` takes a conservative alternative modeled on System One decision classifiers:

- **No invented code.** A provider can only answer `TakeOurs`, `TakeTheirs`, or `Manual`. When a chunk is resolved automatically, `git-weld` replaces it with that side's exact existing code.
- **Line merge first.** Non-overlapping edits and identical edits are merged in memory using the histogram diff algorithm, just like `git merge-file`. Clean files exit `0` without consulting any model.
- **Syntax-aware chunks and context.** `tree-sitter` parses all three versions (`base`, `ours`, and `theirs`) across 6 grammars covering 11 file extensions. Each conflict is widened to the smallest enclosing syntactic items (including leading comments, attributes, and decorators), and signatures of referenced same-file items are hoisted without executable bodies.
- **Strict confidence gate.** A chunk is resolved only when the decision is `TakeOurs` or `TakeTheirs` and its confidence is strictly greater than `--threshold` (default `0.95`). Matching `0.95` exactly leaves conflict markers in place for manual resolution.
- **Post-stitch syntax verification.** After replacing confident chunks, `git-weld` re-parses the merged file. If the result does not parse, it selectively rolls back invalid or mutually incompatible chunks (or all chunks when a safe subset cannot be isolated) back to standard diff3 conflict markers.
- **Idempotent decision cache.** Decisions for untrimmed semantic states are cached in a bundled SQLite database under `<git-common-dir>/git-weld/cache` (shared across linked worktrees) for 30 days. Keys are SHA-256 digests; no source code is stored in the cache.
- **Auditable decision log.** Every decision and non-overlapping diverged item note is appended as JSON Lines to `.git-weld.log` (with size-based rotation to `.1`) so editors and tooling can display the reasoning next to the code.
- **Fail-safe fallback.** Any error in parsing, networking, authentication, schema validation, or stitching leaves standard conflict markers for manual resolution (exit code `1`). Unreadable inputs, unwritable outputs, or invalid CLI flags exit with code `2` and leave `%A` untouched.

## Supported Providers at a Glance

| Provider | Type | Default Model |
|----------|------|---------------|
| `manual` | Built-in no-op | None (manual resolution for all conflicts) |
| `gemini` | Google Gemini Decisions API | `gemini-decision-2` |
| `clef` | Cloudflare Workers AI Clef | `@cf/cloudflare/clef-2` |
| `jev` | TypeSafe AI System One | `jev-latest` |
| `ollama` | Local or self-hosted Ollama System One | User-specified via `OLLAMA_MODEL` |
| `openai` | OpenAI-compatible structured Chat Completions | `gpt-4.1-mini` |
| `mock` | Offline test fixture | Configured via `WELD_MOCK_DECISION` |

See [Provider Overview and Selection](providers/overview.md) for limits, privacy details, and full configuration.

## Reading Guide

| Section | What It Covers |
|---------|----------------|
| [Getting Started](getting-started/installation.md) | Installing `git-weld`, running `git-weld init`, validating with `git-weld doctor`, and integrating with Git. |
| [Using git-weld](guide/how-it-works.md) | The merge pipeline, supported languages, thresholds, dry-run mode, decision cache, `.git-weld.log`, `eval`, and troubleshooting. |
| [Providers](providers/overview.md) | Setup, defaults, request limits, retries, and privacy/security considerations for each backend. |
| [Reference](reference/cli.md) | Complete CLI flags, environment variables, JSON schemas, exit codes, and canonical glossary. |
| [Architecture and Contributing](architecture/overview.md) | Workspace map, module seams, adding a new provider, and architecture decision records (ADRs). |
