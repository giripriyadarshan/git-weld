# Exit Codes and Diagnostics

## Merge Driver Mode

| Exit Code | Meaning | State of `%A` |
|-----------|---------|---------------|
| `0` | Clean merge or every conflict chunk resolved with valid syntax. | Atomically updated; zero conflict markers. |
| `1` | One or more conflicts remain for manual resolution (including dry-run, fallback, or rolled-back chunks). | Atomically updated with diff3 conflict markers on unresolved chunks. |
| `2` | Invalid CLI arguments, unreadable input file (`%O`, `%A`, `%B`), or unwritable output path. | Left untouched. |

## Subcommands

| Subcommand | Exit Code `0` | Exit Code `1` | Exit Code `2` |
|------------|---------------|---------------|---------------|
| `git-weld init` | Repository configured successfully. | Not used. | Not in a Git repo, invalid flags, or Git/filesystem error. |
| `git-weld doctor` | Zero `[fail]` checks (`[warn]` allowed). | One or more `[fail]` checks (missing Git, bad cache, bad provider config, or failed `--live` probe). | Invalid CLI arguments. |
| `git-weld cache` | Command succeeded. | Not used. | Outside a Git repo, cannot open/read/modify cache, or invalid CLI arguments. |
| `git-weld eval` | Evaluation report produced. | Not used. | Invalid threshold, unknown/unconfigured provider, Git `rev-list` failure, or invalid CLI arguments. |
| `git-weld report` | Report emitted (including empty log when `--allow-missing` is set). | Not used. | Missing log without `--allow-missing`, malformed JSONL, invalid `--since` timestamp, or invalid CLI arguments. |

## Diagnostic Message Categories (stderr)

All merge driver diagnostics are prefixed with `git-weld:`:

| Prefix / Pattern | Meaning |
|------------------|---------|
| `<file>: <N> conflicts in <M> chunks (provider: <name>):` | Summary header listing each chunk's item paths (or noting that a chunk is outside every item). |
| `semantic analysis skipped: <reason>` | Unsupported file type, non-UTF-8 input, or syntax error in `base`, `ours`, or `theirs`. |
| `<provider> decided <N> chunks:` | One line per decided chunk showing action, `(cached)` if served from cache, confidence, threshold comparison, and provider reason. |
| `dry-run mode enabled; keeping conflict markers for manual resolution` | `--dry-run` or `WELD_DRY_RUN=1` suppressed auto-resolution. |
| `the stitched result does not parse (...), so chunk(s) ... kept conflict markers` | Post-stitch syntax check selectively rolled back invalid/incompatible chunks (or all chunks). |
| `resolved <X> of <Y> chunks; <Z> left for manual resolution, at lines ...` | Final resolution summary with exact line ranges of remaining conflict markers. |
| `note: both sides changed <item>, but the edits do not overlap, so they were merged line by line` | Advisory note for non-overlapping diverged items (`"kind": "combined"` in `.git-weld.log`). |
| `cannot write <log-path>: <error>` | Decision log write failed; merged output and exit code are unaffected. |
| `unknown provider ...` / `provider <name> is unavailable: ...` / `<name> evaluation failed: ...` | Provider configuration or runtime error; uncached chunks fall back to manual resolution. |
