# CLI Reference

`git-weld` has two modes: **merge driver mode** (when invoked with `-o`, `-a`, `-b`, and `-p`) and **subcommands** (`init`, `doctor`, `cache`, `eval`, and `report`). Driver flags conflict with subcommands (`args_conflicts_with_subcommands = true`) and cannot be combined in one invocation.

## Merge Driver Mode

```text
git-weld -o <BASE> -a <OURS> -b <THEIRS> -p <PATH> [OPTIONS]
```

| Flag | Env Var | Default | Valid Range / Values | Description |
|------|---------|---------|----------------------|-------------|
| `-o`, `--base <FILE>` | | Required | File path (allows leading `-`) | Common ancestor (`%O`). |
| `-a`, `--ours <FILE>` | | Required | File path (allows leading `-`) | Our version and output file (`%A`). |
| `-b`, `--theirs <FILE>` | | Required | File path (allows leading `-`) | Their version (`%B`). |
| `-p`, `--path <PATH>` | | Required | File path (allows leading `-`) | Logical working-tree path (`%P`). |
| `--provider <NAME>` | `WELD_PROVIDER` | `manual` | Non-empty; `manual`, `gemini`, `clef`, `jev`, `ollama`, `openai`, `mock` (case-insensitive) | Decision provider. |
| `--timeout <SECONDS>` | `WELD_TIMEOUT` | `10` | `(0, 3600]` | Maximum evaluation time per file in seconds. |
| `--no-cache` | `WELD_NO_CACHE` | `false` | Boolean (`""`/`0`/`false`/`no`/`off` or `1`/`true`/`yes`/`on`) | Bypass reading and writing `.git/git-weld/cache`. |
| `-l`, `--marker-size <LENGTH>` | | `7` | `1..=65535` | Conflict marker length (`%L`). |
| `--threshold <FLOAT>` | `WELD_THRESHOLD` | `0.95` | `(0, 1]` | Strict confidence gate (`confidence > threshold`). |
| `--dry-run` | `WELD_DRY_RUN` | `false` | Boolean | Evaluate and log decisions without resolving markers. |
| `--base-label <TEXT>` | | `base` | Any string (allows leading `-`) | Label for base section (`%S`). |
| `--ours-label <TEXT>` | | `HEAD` | Any string (allows leading `-`) | Label for ours section (`%X`). |
| `--theirs-label <TEXT>` | | `theirs` | Any string (allows leading `-`) | Label for theirs section (`%Y`). |
| `--log-path <PATH>` | `WELD_LOG_PATH` | `.git-weld.log` | File path | Override decision log output path. |
| `--log-max-bytes <BYTES>` | `WELD_LOG_MAX_BYTES` | `10485760` | `u64` (`0` disables rotation; empty uses default) | Max bytes before rotating log to `<log-path>.1`. |
| `-h`, `--help` | | | | Print help. |
| `-V`, `--version` | | | | Print version. |

## `git-weld init`

Configures the local Git repository to use `git-weld`.

```text
git-weld init [OPTIONS]
```

| Flag | Default | Description |
|------|---------|-------------|
| `--provider <NAME>` | Unset | Bakes `--provider <NAME>` into `merge.git-weld.driver` (must match `clef`, `gemini`, `jev`, `manual`, `mock`, `ollama`, or `openai`, case-insensitive). |
| `--threshold <FLOAT>` | Unset | Bakes `--threshold <FLOAT>` into `merge.git-weld.driver` (`(0, 1]`). |
| `--extensions <LIST>` | All 11 supported | Comma-separated extensions for `.gitattributes` or `<git-common-dir>/info/attributes` (leading dots optional). |
| `--local-attributes` | `false` | Write `merge=git-weld` entries to `<git-common-dir>/info/attributes` instead of `.gitattributes` (conflicts with `--no-gitattributes`). |
| `--no-gitattributes` | `false` | Do not create or update `.gitattributes` (conflicts with `--local-attributes`). |
| `--no-exclude` | `false` | Do not add `.git-weld.log` and `.git-weld.log.1` to `<git-common-dir>/info/exclude`. |

## `git-weld doctor`

Checks Git availability, `git-weld` on `PATH`, repository integration (including `merge.git-weld.recursive = binary`), `.gitattributes` and `<git-common-dir>/info/attributes`, decision cache health, and provider configuration.

```text
git-weld doctor [OPTIONS]
```

| Flag | Env Var | Default | Description |
|------|---------|---------|-------------|
| `--provider <NAME>` | `WELD_PROVIDER` | `manual` | Provider to validate. |
| `--timeout <SECONDS>` | `WELD_TIMEOUT` | `10` | Timeout used when `--live` probes the provider. |
| `--live` | | `false` | Send a synthetic one-chunk probe request to the configured provider. |

## `git-weld cache`

Inspects, prunes, or clears `<git-common-dir>/git-weld/cache`.

```text
git-weld cache stats [--json]
git-weld cache prune
git-weld cache clear
```

- `stats`: prints cache path, total entries, active entries, expired entries, file size in bytes, and TTL seconds (or JSON with `--json`).
- `prune`: removes expired entries and prints the count removed.
- `clear`: removes every cached decision and prints the count removed.

## `git-weld eval`

Replays historical two-parent merge commits and reports decision quality metrics.

```text
git-weld eval [OPTIONS]
```

| Flag | Env Var | Default | Description |
|------|---------|---------|-------------|
| `--repo <PATH>` | | `.` | Git repository to scan. |
| `--rev-range <RANGE>` | | `HEAD` | Revision or range passed to `git rev-list --merges --parents`. |
| `--max-commits <N>` | | `50` | Maximum number of merge commits to inspect. |
| `--provider <NAME>` | `WELD_PROVIDER` | `manual` | Provider to evaluate (`manual` inspects ground truth only). |
| `--threshold <FLOAT>` | `WELD_THRESHOLD` | `0.95` | Auto-resolution threshold (`(0, 1]`). |
| `--timeout <SECONDS>` | `WELD_TIMEOUT` | `10` | Per-file evaluation timeout (`(0, 3600]`). |
| `--no-cache` | `WELD_NO_CACHE` | `false` | Bypass the decision cache. |
| `--json` | | `false` | Emit JSON (`EvalReport`) instead of a summary table. |

## `git-weld report`

Parses `.git-weld.log` (deduplicating the newest record per `(file, chunk)` and `(file, item)`), optionally inspects Git for currently unmerged files, and emits sanitized GitHub-flavored Markdown or JSON (`MergeReport`).

```text
git-weld report [OPTIONS]
```

| Flag | Env Var | Default | Description |
|------|---------|---------|-------------|
| `--repo <PATH>` | | `.` | Git repository containing the decision log and unmerged index state. |
| `--log-path <PATH>` | `WELD_LOG_PATH` | `.git-weld.log` | Override decision log path (relative to `--repo` or absolute). |
| `--since <RFC3339>` | | Unset | Include only records at or after this UTC RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SSZ`). |
| `--format <FORMAT>` | | `markdown` | Output format: `markdown` or `json`. |
| `--allow-missing` | | `false` | Treat a missing decision log as empty instead of exiting with code `2`. |
| `--no-git` | | `false` | Skip inspecting Git for currently unmerged files. |
