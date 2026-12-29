# GitHub Actions Integration

`git-weld` ships two composite GitHub Actions directly in this repository:

- **`giripriyadarshan/git-weld`** (root `action.yml`): detects conflicting pull requests, runs a full syntax-verified `git-weld` merge inside an isolated detached worktree, and posts or updates a single sticky PR comment (plus `$GITHUB_STEP_SUMMARY`). Optionally opens a helper sub-PR in `mode: pr`.
- **`giripriyadarshan/git-weld/actions/setup`** (`actions/setup/action.yml`): installs the checksum-verified `git-weld` binary (with optional SLSA build provenance verification via `gh attestation verify`) and adds it to `PATH` for custom CI steps.

## Why `on: pull_request` Does Not Work on Conflicted PRs

When a pull request has merge conflicts, GitHub cannot construct `refs/pull/<N>/merge`, so `on: pull_request` workflows do not run at all. GitHub also does not re-trigger `pull_request` workflows on open PRs when the base branch advances.

To catch conflicts reliably without exposing repository secrets to untrusted fork code via `pull_request_target`, use any of these triggers:

1. **Base-branch `push` (`examples/github-workflows/git-weld-on-push.yml`)**: triggers whenever `main` advances, scans open PRs targeting `main` locally with `git merge-tree --write-tree`, and analyzes conflicted PRs that changed since the last run.
2. **Manual `workflow_dispatch`**: re-runs the same base-branch scan on demand, or targets a single pull request when `pull-request` is passed.
3. **ChatOps `issue_comment` (`examples/github-workflows/git-weld-chatops.yml`)**: triggers on demand when a collaborator posts a standalone `/weld` line on a pull request.

## Delivery Modes

| Mode | Behavior | Branch Writes | Token Requirements |
|------|----------|---------------|--------------------|
| `comment` (default) | Runs a full syntax-verified merge in a detached worktree (`WELD_DRY_RUN=0`, not dry-run mode), discards the worktree, exports a `.patch` file to `patches-dir`, and posts/updates a sticky PR comment with a bounded collapsible diff preview and `git-weld report` breakdown. | None | `contents: read`, `pull-requests: write`, `issues: write` |
| `pr` (opt-in) | When every conflict resolves cleanly (`all_resolved: true` and at least one chunk decided) on a same-repo PR, commits in the detached worktree, pushes strictly to the bot-owned branch `git-weld/pr-<N>`, and creates or updates a helper sub-PR targeting the PR's head branch. Falls back to `comment` mode on partial conflicts, fork PRs, or HTTP `403` errors. | `git-weld/pr-<N>` only (never the author's branch) | `contents: write`, `pull-requests: write`, `issues: write` |

In `mode: pr`, enable **Allow GitHub Actions to create and approve pull requests** under **Settings > Actions > General** so `GITHUB_TOKEN` can open the helper sub-PR. Merging that helper sub-PR into the original PR branch triggers downstream CI even when using the built-in `GITHUB_TOKEN`.

## Workflow Permissions

Always grant **both** `pull-requests: write` and `issues: write` when posting sticky PR comments. GitHub's REST API routes PR conversation comments through `/repos/{owner}/{repo}/issues/{pr}/comments`, which can return `403 Forbidden` if `issues: write` is omitted.

## Conflict-Blob Fingerprinting and Scan Budgets

On `push` events, unrelated merges to `main` can otherwise re-evaluate the same stale conflicted PRs repeatedly. To prevent unnecessary provider API calls and comment churn:

- `git merge-tree --write-tree -z --no-messages` collects the exact conflicted `(mode, oid, stage, path)` tuples without modifying the checkout.
- A SHA-256 fingerprint covering those sorted tuples plus `provider`, `threshold`, `mode`, and `extensions` is embedded in the sticky comment marker (`<!-- git-weld-action fingerprint=<hash> -->`).
- If an existing sticky comment matches that fingerprint on a `push` event, the action skips the detached worktree, provider call, and comment update entirely. Invoking `/weld` forces a fresh evaluation.
- `max-scan-prs` (default `30`) bounds cheap local `git merge-tree` checks, while `max-prs` (default `10`) bounds expensive provider evaluations.
- On `push`, PRs that conflict only on unsupported files (zero decided chunks and zero combined items, with no prior sticky comment) are skipped silently to avoid comment noise.

## Shallow Clone Handling

Three-way conflict detection requires the common ancestor commit (`git merge-base`). Always configure `actions/checkout` with `fetch-depth: 0`. If a shallow clone lacks the merge base, the action fails fast with an actionable error instead of running an unbounded `git fetch --unshallow`.

## WAL-Safe Decision Cache Caching

`git-weld` opens the SQLite decision cache at `<git-common-dir>/git-weld/cache` in WAL mode. When caching decisions in GitHub Actions:

1. Cache the **directory** `.git/git-weld` (not just the single file `.git/git-weld/cache`).
2. Use a rolling key (`git-weld-cache-${{ github.run_id }}`) with `restore-keys: git-weld-cache-` because `actions/cache` keys are immutable.
3. When caching is enabled (`no-cache: "false"`), the action automatically runs `git-weld cache prune` at the end of the run, which runs `PRAGMA wal_checkpoint(TRUNCATE)` so WAL frames are flushed into the main database file before cache upload.

## Base-Branch `push` Workflow

Copy [`examples/github-workflows/git-weld-on-push.yml`](https://github.com/giripriyadarshan/git-weld/blob/main/examples/github-workflows/git-weld-on-push.yml) to `.github/workflows/git-weld-on-push.yml`:

```yaml
name: git-weld PR Conflict Check (on push)

on:
  push:
    branches:
      - main

concurrency:
  group: git-weld-push-${{ github.ref }}
  cancel-in-progress: true

permissions:
  contents: read
  pull-requests: write
  issues: write

jobs:
  analyze-conflicts:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0

      - name: Restore git-weld decision cache
        uses: actions/cache@v6
        with:
          path: .git/git-weld
          key: git-weld-cache-${{ github.run_id }}
          restore-keys: |
            git-weld-cache-

      - name: Analyze conflicting pull requests
        id: weld
        uses: giripriyadarshan/git-weld@v0.1.0
        env:
          GEMINI_API_KEY: ${{ secrets.GEMINI_API_KEY }}
        with:
          mode: comment
          provider: gemini
          threshold: "0.95"
          max-scan-prs: "30"
          max-prs: "10"
          include-diff: "true"
          verify-attestation: "true"
```

## ChatOps `/weld` Workflow

Copy [`examples/github-workflows/git-weld-chatops.yml`](https://github.com/giripriyadarshan/git-weld/blob/main/examples/github-workflows/git-weld-chatops.yml) to `.github/workflows/git-weld-chatops.yml`. Only commenters whose `author_association` is in `allowed-associations` (default `OWNER,MEMBER,COLLABORATOR`) trigger `git-weld`.

## Pinning Versions and Release Cadence

Because the composite actions live in the main `giripriyadarshan/git-weld` repository, Action updates share release tags with the Rust binary.

- `setup.py` infers the binary version from `GITHUB_ACTION_REF` **only** when it matches a full semver tag (`vX.Y.Z` or `vX.Y.Z-rc.N`).
- Floating major tags (`@v0`, `@v1`), branch refs (`@main`), and commit SHAs fall back to `latest` unless you pass an explicit `version` input.
- To install a prerelease tag when using a floating ref or commit SHA, pass `version` explicitly (for example `version: v0.1.0-rc.6`) because GitHub's `releases/latest` endpoint only resolves stable releases.
- For SHA-pinned security hygiene, pin both the action commit SHA and the `version` input together.

## Security Boundaries

- **Fork isolation.** Fork PRs are skipped by default (`allow-forks: "false"`) so untrusted forks cannot trigger provider calls or read secrets.
- **Git hardening.** Every Git command runs with `core.hooksPath=/dev/null`, `core.fsmonitor=false`, `submodule.recurse=false`, and LFS smudge/process filters disabled.
- **Attribute precedence.** Fallback `merge=git-weld` entries are supplied through `core.attributesFile` (lowest Git attribute precedence), so repository `.gitattributes` rules such as `binary` or `-merge` are always honored.
- **Comment sanitization.** `git-weld report` escapes table delimiters, HTML tags, Markdown link brackets, bare `http://`/`https://` autolinks, and inserts a zero-width space after `@` so untrusted paths or provider reasons cannot break tables, render phishing links, or trigger `@mention` notifications.

## Inputs and Outputs Reference

### Root Action (`giripriyadarshan/git-weld`) Inputs

| Input | Default | Description |
|-------|---------|-------------|
| `mode` | `comment` | `comment` (zero branch writes) or `pr` (helper sub-PR `git-weld/pr-<N>`). |
| `provider` | `manual` | Provider name (`manual`, `gemini`, `clef`, `jev`, `ollama`, `openai`, `mock`). |
| `threshold` | `0.95` | Strict confidence threshold in `(0, 1]`. |
| `timeout` | `10` | Per-file provider timeout in seconds. |
| `extensions` | All 11 supported | Comma-separated extensions registered via `core.attributesFile`. |
| `no-cache` | `false` | Bypass `.git/git-weld/cache`. |
| `token` | `${{ github.token }}` | GitHub token for API requests and optional helper sub-PRs. |
| `pull-request` | `""` | Explicit PR number to analyze. |
| `base-branch` | `""` | Base branch for `push` scans (defaults to `GITHUB_REF_NAME`). |
| `label` | `""` | Optional PR label filter for `push` scans. |
| `include-drafts` | `false` | Include draft PRs during `push` scans. |
| `max-scan-prs` | `30` | Maximum candidate PRs checked locally with `git merge-tree`. |
| `max-prs` | `10` | Maximum conflicted PRs evaluated by the provider. |
| `allow-forks` | `false` | Permit running on fork PRs. |
| `command` | `/weld` | Standalone ChatOps command line matched on `issue_comment`. |
| `allowed-associations` | `OWNER,MEMBER,COLLABORATOR` | Permitted commenter associations for ChatOps. |
| `comment` | `true` | Create or update sticky PR comments. |
| `include-diff` | `true` | Embed bounded collapsible diff preview for resolved chunks. |
| `fail-on-unresolved` | `false` | Exit `1` when evaluated conflicted PRs remain unresolved. |
| `version` | `""` | Explicit `git-weld` release version or tag. |
| `repository` | `giripriyadarshan/git-weld` | Release repository in `owner/name` format. |
| `target` | `""` | Optional Rust target triple override. |
| `verify-attestation` | `false` | Verify SLSA build provenance with `gh attestation verify`. |
| `binary-path` | `""` | Pre-existing `git-weld` binary path (skips download). |

### Root Action Outputs

| Output | Description |
|--------|-------------|
| `checked-prs` | Number of PRs checked with `git merge-tree`. |
| `conflicted-prs` | Number of conflicted PRs found. |
| `resolvable-prs` | Number of conflicted PRs cleanly resolved by `git-weld`. |
| `manual-prs` | Number of conflicted PRs requiring manual resolution. |
| `helper-prs` | Number of helper sub-PRs created or updated in `pr` mode. |
| `patches-dir` | Directory containing per-PR `.patch` files for resolved chunks. |
| `results-json` | JSON array of per-PR status records. |

### Setup Action (`giripriyadarshan/git-weld/actions/setup`)

Accepts `version`, `repository`, `install-dir`, `target`, `verify-attestation`, `binary-path`, and `token` (defaults to `${{ github.token }}`, forwarded as `GH_TOKEN` when `verify-attestation` is `"true"` and `GH_TOKEN` is not already set), and outputs `version` and `binary`.
