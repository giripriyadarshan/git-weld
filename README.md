# git-weld

A model-agnostic semantic Git merge driver in Rust.

[![CI](https://github.com/giripriyadarshan/git-weld/actions/workflows/ci.yml/badge.svg)](https://github.com/giripriyadarshan/git-weld/actions/workflows/ci.yml)
[![Docs](https://github.com/giripriyadarshan/git-weld/actions/workflows/docs.yml/badge.svg)](https://giripriyadarshan.github.io/git-weld/)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust 1.90+](https://img.shields.io/badge/Rust-1.90%2B-orange.svg)](https://www.rust-lang.org)

**[Documentation](https://giripriyadarshan.github.io/git-weld/)** | **[Quickstart](https://giripriyadarshan.github.io/git-weld/getting-started/quickstart.html)** | **[Providers](https://giripriyadarshan.github.io/git-weld/providers/overview.html)** | **[CLI Reference](https://giripriyadarshan.github.io/git-weld/reference/cli.html)** | **[Changelog](CHANGELOG.md)**

`git-weld` runs a standard three-way line merge first, isolates remaining conflicts into syntax-aware chunks of whole code items with `tree-sitter`, hoists referenced signatures from the same file, and asks a configured System One decision model (or an OpenAI-compatible structured-output endpoint) whether either side alone already preserves both changes. When a decision is confident and the stitched file parses cleanly, it keeps that side's exact code; otherwise it leaves standard diff3 conflict markers for manual resolution.

## Why git-weld?

- **Line merge first.** Non-overlapping and identical edits combine in memory using histogram diff (matching `git merge-file`). Clean merges exit `0` without consulting a model, while optionally flagging non-overlapping diverged items for review.
- **Syntax-aware chunks and hoisted context.** `tree-sitter` parses all three versions (`base`, `ours`, and `theirs`), widens conflicts to whole items (including leading comments, attributes, and decorators), and hoists referenced same-file signatures without executable bodies.
- **Pluggable, model-agnostic providers.** Use Google Gemini Decisions (`gemini`), Cloudflare Workers AI Clef (`clef`), TypeSafe AI Jev (`jev`), local or self-hosted Ollama System One models (`ollama`), OpenAI-compatible endpoints (`openai`), the built-in manual provider (`manual`), or the offline fixture (`mock`).
- **Cached, strictly gated, and syntax-checked.** Untrimmed decisions are cached in SQLite under `<git-common-dir>/git-weld/cache` (30-day TTL, shared across worktrees, no source code stored). Only `TakeOurs` or `TakeTheirs` strictly above `--threshold` (default `0.95`) auto-resolve, and stitched output is re-parsed with selective rollback if needed.
- **Auditable and fail-safe.** Every decision and combined-item note is appended as JSON Lines to `.git-weld.log` (rotated to `.1`). Any parse, network, auth, timeout, or schema error falls back safely to conflict markers (exit `1`), while I/O or CLI errors exit `2` and leave `%A` untouched.

## Quickstart

### 1. Install

Install a prebuilt binary via the checksum-verified installer, Homebrew, Scoop, signed Linux repositories (APT, RPM, Arch Pacman), `cargo-binstall`, or Nix, or build from source (requires Rust 1.90+, a C compiler for `ring`, bundled SQLite, and `tree-sitter` grammars, and Git; `cmake` is not required):

```sh
# Linux / macOS checksum-verified installer (stable releases):
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/giripriyadarshan/git-weld/releases/latest/download/install.sh | sh

# Windows PowerShell checksum-verified installer (stable releases):
# irm https://github.com/giripriyadarshan/git-weld/releases/latest/download/install.ps1 | iex

# Homebrew (macOS / Linux, stable releases):
# brew install giripriyadarshan/tap/git-weld

# Scoop (Windows, stable releases):
# scoop bucket add giripriyadarshan https://github.com/giripriyadarshan/scoop-bucket && scoop install git-weld

# cargo-binstall (or --git https://github.com/giripriyadarshan/git-weld for prereleases):
# cargo binstall git-weld

# Nix flake:
# nix profile install github:giripriyadarshan/git-weld

# From crates.io or a local checkout:
# cargo install git-weld --locked
# cargo install --path crates/git-weld --locked
```

Stable releases publish to signed APT, RPM, and Arch Pacman repositories (`giripriyadarshan/apt-repo`, `giripriyadarshan/rpm-repo`, and `giripriyadarshan/arch-repo`), and every [GitHub Release](https://github.com/giripriyadarshan/git-weld/releases) attaches `.deb`, `.rpm`, `.pkg.tar.zst`, `SHA256SUMS`, and build provenance attestations. See [Installation](https://giripriyadarshan.github.io/git-weld/getting-started/installation.html) for repository setup, prerelease flags, checksum commands, and `gh attestation verify`.

### 2. Initialize a Repository

Run `git-weld init` inside the repository that should use it:

```sh
git-weld init --provider ollama
```

This configures local `merge.git-weld.*` settings (including `recursive = binary`), adds `merge=git-weld` entries to `.gitattributes`, and adds `.git-weld.log` and `.git-weld.log.1` to `<git-common-dir>/info/exclude`.

### 3. Configure Provider Settings and Verify

Keep credentials in environment variables rather than `.git/config`:

```sh
# Local Ollama (nothing leaves your machine):
export OLLAMA_MODEL="kev:0.8b-bf16"

# Verify Git setup, cache health, and send a live 1-chunk probe:
git-weld doctor --provider ollama --live
```

### 4. Merge as Usual

During `git merge`, `git rebase`, `git cherry-pick`, or `git stash pop`, `git-weld` reports each chunk and decision on stderr:

```text
git-weld: src/lib.rs: 3 conflicts in 3 chunks (provider: jev):
git-weld:   chunk 1: fn alpha
git-weld:   chunk 2: impl Counter > fn get
git-weld:   chunk 3: fn gamma
git-weld: jev decided 3 chunks:
git-weld:   chunk 1: TakeOurs, confidence 0.98, above the 0.95 threshold: jev-1.13.0 chose TakeOurs (probabilities: Manual 0.01, TakeOurs 0.98, TakeTheirs 0.01)
git-weld:   chunk 2: Manual, confidence 0.72: jev-1.13.0 chose Manual (probabilities: Manual 0.72, TakeOurs 0.2, TakeTheirs 0.08)
git-weld:   chunk 3: TakeTheirs, confidence 0.97, above the 0.95 threshold: jev-1.13.0 chose TakeTheirs (probabilities: Manual 0.02, TakeOurs 0.01, TakeTheirs 0.97)
git-weld: resolved 2 of 3 chunks; 1 left for manual resolution, at lines 9-19
```

Useful day-to-day commands:

- Preview decisions without resolving markers: `WELD_DRY_RUN=1 git merge <branch>`
- Summarize `.git-weld.log` as Markdown or JSON: `git-weld report [--since <RFC3339>] [--format json]`
- Inspect, prune, or clear cached decisions: `git-weld cache stats|prune|clear`
- Benchmark a provider on historical merge commits: `git-weld eval --provider <name> [--json]`

## How It Works

1. **Line merge.** Merges `base`, `ours`, and `theirs` in memory with histogram diff. Clean merges exit `0` without calling a model.
2. **AST chunking and signature hoisting.** Parses all three versions with `tree-sitter`, widens conflicts to whole items, and collects referenced same-file signatures without bodies.
3. **Cache lookup and batched evaluation.** Checks `<git-common-dir>/git-weld/cache` by SHA-256 hash; sends only cache misses in one request, trimming lower-priority signatures if needed to stay within provider size limits (trimmed answers are never cached).
4. **Gate, stitch, verify, and log.** Replaces `TakeOurs`/`TakeTheirs` chunks strictly above `--threshold` (`0.95`), verifies stitched syntax (selectively rolling back invalid or incompatible chunks), replaces `%A` atomically preserving permissions, and appends JSONL records to `.git-weld.log`.

See [How a Merge Runs](https://giripriyadarshan.github.io/git-weld/guide/how-it-works.html) for the full pipeline diagram, trimming priority order, and fallback matrix.

## Supported Languages

| Language | Extensions | `tree-sitter` Grammar |
|----------|------------|-----------------------|
| Rust | `.rs` | `tree-sitter-rust` |
| Python | `.py` | `tree-sitter-python` |
| Go | `.go` | `tree-sitter-go` |
| JavaScript / JSX | `.js`, `.jsx`, `.mjs`, `.cjs` | `tree-sitter-javascript` |
| TypeScript | `.ts`, `.mts`, `.cts` | `tree-sitter-typescript` |
| TSX | `.tsx` | `tree-sitter-typescript` (TSX) |

Unsupported extensions fall back safely to standard diff3 line-merge conflict markers (exit code `1`).

## Providers

Select a provider with `--provider` or `WELD_PROVIDER` (default: `manual`). Names ignore ASCII case.

| Provider | Behavior | Settings (Defaults) |
|----------|----------|---------------------|
| `manual` | Built-in manual provider: no model is consulted; conflicts stay for manual resolution. | None |
| `gemini` | Google Gemini Decisions API (`POST /v1beta/decisions`, `512 KiB`, max 1,000 chunks). | `GEMINI_API_KEY` (required), `GEMINI_DECISION_MODEL` (`gemini-decision-2`), `GEMINI_BASE_URL` (`https://generativelanguage.googleapis.com`) |
| `clef` | Cloudflare Workers AI Clef (`128 KiB`). | `CLOUDFLARE_API_TOKEN` (required), `CLOUDFLARE_ACCOUNT_ID` (required), `CLOUDFLARE_CLEF_MODEL` (`@cf/cloudflare/clef-2`), `CLOUDFLARE_BASE_URL` (`https://api.cloudflare.com`) |
| `jev` | TypeSafe AI [Jev](https://docs.typesafe.ai) System One (`POST /v1/systemone`, `128 KiB`). | `TYPESAFE_API_KEY` (required), `TYPESAFE_DEFAULT_MODEL` (`jev-latest`), `TYPESAFE_BASE_URL` (`https://api.typesafe.ai`) |
| `ollama` | [Ollama](https://ollama.com) System One models (`kev`, `laya`, `clef`, etc., `128 KiB`). | `OLLAMA_MODEL` (required), `OLLAMA_HOST` (`http://127.0.0.1:11434`), `OLLAMA_API_KEY` (optional) |
| `openai` | OpenAI-compatible structured `/v1/chat/completions` (`256 KiB`; self-assessed confidence). | `OPENAI_API_KEY` (remote only), `OPENAI_MODEL` (`gpt-4.1-mini`), `OPENAI_BASE_URL` (`https://api.openai.com`) |
| `mock` | Offline fixture for tests (not cached). | `WELD_MOCK_DECISION` (one decision object or array matching chunk count) |

With `gemini`, `clef`, `jev`, `openai`, or a remote `ollama` host, the code of every conflicting chunk and its same-file hoisted signatures leaves your machine. Remote URLs must use HTTPS (plain HTTP is allowed only for loopback). Review each provider's data-handling terms before enabling it on private repositories. See [Providers](https://giripriyadarshan.github.io/git-weld/providers/overview.html) and [Security, Privacy, and Network Behavior](https://giripriyadarshan.github.io/git-weld/providers/security-and-privacy.html).

## GitHub Actions

This repository ships two composite GitHub Actions:

- **`giripriyadarshan/git-weld`** (root [`action.yml`](action.yml)): scans open pull requests on `push` to `main`, `workflow_dispatch`, or ChatOps `/weld` comments, runs syntax-verified `git-weld` merges in an isolated detached worktree, posts or updates sticky PR reports with diff previews and `.patch` artifacts, and optionally opens helper sub-PRs (`mode: pr`).
- **`giripriyadarshan/git-weld/actions/setup`** ([`actions/setup/action.yml`](actions/setup/action.yml)): installs the checksum-verified `git-weld` binary (with optional SLSA build provenance verification via `gh attestation verify`) onto `PATH`.

Add `.github/workflows/git-weld-on-push.yml` (always set `fetch-depth: 0` and grant both `pull-requests: write` and `issues: write` for sticky PR comments):

```yaml
name: git-weld PR Conflict Check (on push)

on:
  push:
    branches:
      - main

permissions:
  contents: read
  pull-requests: write
  issues: write

jobs:
  analyze-conflicts:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0

      - uses: actions/cache@v6
        with:
          path: .git/git-weld
          key: git-weld-cache-${{ github.run_id }}
          restore-keys: git-weld-cache-

      - uses: giripriyadarshan/git-weld@v0.1.0
        env:
          GEMINI_API_KEY: ${{ secrets.GEMINI_API_KEY }}
        with:
          mode: comment
          provider: gemini
          threshold: "0.95"
          verify-attestation: "true"
```

For on-demand `/weld` runs on pull requests, add the ChatOps workflow from [`examples/github-workflows/`](examples/github-workflows/). To pin a prerelease tag, pass an explicit `version` input (for example `version: v0.1.0-rc.6`). See the [GitHub Actions guide](https://giripriyadarshan.github.io/git-weld/guide/github-actions.html) for full inputs, outputs, caching notes, and security boundaries.

## Documentation

Full guides, configuration references, and architecture notes are published with mdBook on GitHub Pages:

- **[Installation](https://giripriyadarshan.github.io/git-weld/getting-started/installation.html)** and **[Git Integration](https://giripriyadarshan.github.io/git-weld/getting-started/git-integration.html)**
- **[Supported Languages](https://giripriyadarshan.github.io/git-weld/guide/languages.html)**, **[Decision Cache](https://giripriyadarshan.github.io/git-weld/guide/decision-cache.html)**, **[Decision Log](https://giripriyadarshan.github.io/git-weld/guide/decision-log.html)**, and **[GitHub Actions](https://giripriyadarshan.github.io/git-weld/guide/github-actions.html)**
- **[Benchmarking with `eval`](https://giripriyadarshan.github.io/git-weld/guide/eval.html)** and **[Troubleshooting](https://giripriyadarshan.github.io/git-weld/guide/troubleshooting.html)**
- **[CLI Reference](https://giripriyadarshan.github.io/git-weld/reference/cli.html)**, **[Environment Variables](https://giripriyadarshan.github.io/git-weld/reference/environment-variables.html)**, **[Schemas](https://giripriyadarshan.github.io/git-weld/reference/schemas.html)**, and **[Exit Codes](https://giripriyadarshan.github.io/git-weld/reference/exit-codes.html)**
- **[Architecture Overview](https://giripriyadarshan.github.io/git-weld/architecture/overview.html)**, **[Adding a Provider](https://giripriyadarshan.github.io/git-weld/architecture/adding-a-provider.html)**, and **[Glossary](https://giripriyadarshan.github.io/git-weld/reference/glossary.html)**

To preview the documentation locally with [mdBook](https://rust-lang.github.io/mdBook/):

```sh
mdbook serve docs
# Or build static HTML into docs/book/:
mdbook build docs
```

## Development and Architecture

Run the repository checks locally (tests use disposable Git repositories and scripted localhost servers, with zero network access):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo audit --deny warnings
cargo kani --workspace --output-format=terse -j
mdbook build docs
```

Core seams: `git_weld::run_driver` orchestrates the merge pipeline, `SemanticMerge` handles AST analysis and syntax-verified stitching, `SystemOneClient` implements the shared `/v1/systemone` HTTP client and signature trimming, and `provider::evaluate_with_cache` coordinates cache hits and batched provider calls.

```text
Cargo.toml                             Workspace, shared dependencies, release config
CHANGELOG.md                           Release changelog generated by git-cliff
cliff.toml                             git-cliff changelog and release-notes configuration
GLOSSARY.md                            Canonical domain terms
CODING_STANDARDS.md                    Coding standards and review invariants
CONTRIBUTING.md                        Checks, adding a provider, and release workflow
docs/                                  mdBook site (book.toml, src/) and ADRs (adr/)
flake.nix                              Nix flake (package and dev shell)
packaging/                             nfpm config, Homebrew, Scoop, and Arch PKGBUILD templates
scripts/                               Checksum-verified install.sh and install.ps1
.github/workflows/                     CI, Docs (GitHub Pages), and Release workflows
crates/git-weld/src/main.rs            Thin clap CLI entry point and ExitCode mapping
crates/git-weld/src/commands.rs        init, doctor, cache, and eval subcommands
crates/git-weld/src/lib.rs             run_driver merge driver seam, diagnostics, logging
crates/git-weld/src/merge.rs           Line merge, conflict markers, and atomic output
crates/git-weld/src/semantic.rs        SemanticMerge: AST outlines, chunks, syntax check
crates/git-weld/src/semantic/items.rs  Item extraction, signatures, references, fingerprints
crates/git-weld/src/semantic/state.rs  Semantic state: chunks and hoisted signatures
crates/git-weld/src/semantic/lang/     Rust, Python, Go, and JS/TS/TSX grammar adapters
crates/git-weld/src/cache.rs           The .git/git-weld/cache SQLite decision cache
crates/git-weld/src/provider.rs        Decision schema, SystemOneProvider, evaluate_with_cache
crates/git-weld/src/provider/http.rs   SystemOneClient shared protocol, retries, trimming
crates/git-weld/src/provider/          gemini, clef, jev, ollama, openai, and mock providers
crates/git-weld/src/eval.rs            Historical merge commit evaluation harness
crates/git-weld/src/log.rs             The .git-weld.log JSONL writer and rotation
crates/git-weld/tests/                 In-process, CLI, provider HTTP, and Git tests
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [CODING_STANDARDS.md](CODING_STANDARDS.md) before opening a pull request.

## License

Licensed under the [MIT License](LICENSE).
