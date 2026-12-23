# Quickstart

This walkthrough sets up `git-weld` in a Git repository, configures a provider, verifies your environment, and runs a merge.

## 1. Initialize the Repository

Run `git-weld init` inside the repository where you want semantic merges.

For a local setup with Ollama:

```sh
git-weld init --provider ollama
```

For a cloud System One provider such as Jev or Gemini:

```sh
git-weld init --provider jev
# or:
git-weld init --provider gemini
# or:
git-weld init --provider clef
```

You can also omit `--provider` and select a provider at runtime using `WELD_PROVIDER`:

```sh
git-weld init
```

`git-weld init` prints what it configured:

```text
configured local merge.git-weld driver
updated /path/to/repo/.gitattributes (11 added)
updated /path/to/repo/.git/info/exclude (2 added)
```

See [Git Integration](git-integration.md) for customizing extensions, thresholds, and avoiding edits to tracked `.gitattributes`.

## 2. Export Provider Credentials and Model Settings

Keep API keys and host settings in your shell environment rather than `.git/config`.

For local Ollama (nothing leaves your machine):

```sh
export OLLAMA_MODEL="kev:0.8b-bf16"
# Optional if not running on the default http://127.0.0.1:11434:
# export OLLAMA_HOST="http://127.0.0.1:11434"
```

For TypeSafe AI Jev:

```sh
export TYPESAFE_API_KEY="your-api-key"
```

For Google Gemini Decisions:

```sh
export GEMINI_API_KEY="your-api-key"
```

For Cloudflare Workers AI Clef:

```sh
export CLOUDFLARE_API_TOKEN="your-api-token"
export CLOUDFLARE_ACCOUNT_ID="your-account-id"
```

For an OpenAI-compatible endpoint:

```sh
export OPENAI_API_KEY="your-api-key"
# Optional:
# export OPENAI_MODEL="gpt-4.1-mini"
```

See [Providers](../providers/overview.md) for complete setup guides and privacy considerations.

## 3. Verify with `git-weld doctor`

Check Git, local driver registration, `.gitattributes`, the SQLite cache, and provider settings:

```sh
git-weld doctor --provider ollama
```

Add `--live` to send a synthetic one-chunk probe request to verify connectivity, authentication, and response schema parsing:

```sh
git-weld doctor --provider ollama --live
```

When everything is healthy, `doctor` prints `[ok]` checks and exits `0`:

```text
[ok] git: git version 2.49.0
[ok] repository: /path/to/repo
[ok] merge driver: git-weld -o %O -a %A -b %B -p %P -l %L --base-label %S --ours-label %X --theirs-label %Y --provider ollama
[ok] .gitattributes: merge=git-weld entry present
[ok] cache: /path/to/repo/.git/git-weld/cache (0 active, 0 expired, 16384 bytes)
[ok] provider: ollama configured
[ok] live probe: TakeOurs, confidence 0.84
```

Note that if you baked `--provider` into `git-weld init`, `doctor` still defaults to checking `WELD_PROVIDER` or `manual` unless you pass `--provider <name>` explicitly.

## 4. Merge or Rebase as Usual

When you run `git merge`, `git rebase`, `git cherry-pick`, or `git stash pop`, Git calls `git-weld` for files matching `merge=git-weld`.

For a file with three conflicts, `git-weld` prints a clear summary to stderr:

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

Chunks 1 and 3 are resolved automatically using the chosen side's exact code. Chunk 2 keeps standard diff3 conflict markers. Edit the remaining marked region, remove the markers, `git add` the file, and continue the merge or rebase.

## 5. Try Safe Preview Workflows First

### Dry-Run Mode

Before letting a provider auto-resolve conflicts in a repository, evaluate decisions without modifying any conflict markers:

```sh
WELD_DRY_RUN=1 git merge feature-branch
```

All decisions are printed to stderr and recorded in `.git-weld.log` with `"resolved": false`, while every conflict keeps its markers for manual resolution.

### Standalone Three-File Invocation

You can invoke `git-weld` directly on three files outside a Git merge:

```sh
git-weld -o base.rs -a ours.rs -b theirs.rs -p src/example.rs --provider ollama
```

`git-weld` writes the merged output atomically into `ours.rs`, leaves `base.rs` and `theirs.rs` untouched, and exits `0` when no conflict markers remain or `1` when manual resolution is still needed.

## Next Steps

- Read [How a Merge Runs](../guide/how-it-works.md) to understand chunk widening, signature hoisting, syntax verification, and rollback.
- Run [`git-weld eval`](../guide/eval.md) on past merge commits to calibrate your confidence threshold.
- Inspect decisions in [`.git-weld.log`](../guide/decision-log.md) and manage cached answers with [`git-weld cache`](../guide/decision-cache.md).
