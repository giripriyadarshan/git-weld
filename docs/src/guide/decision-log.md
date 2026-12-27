# Decision Log and Editor Integration

Every time a provider decides chunks (or a line merge combines non-overlapping edits inside the same item), `git-weld` appends JSON Lines records to `.git-weld.log`. Editor plugins, review scripts, and CI hooks can read this file to display why each chunk was resolved or left for manual resolution.

## Location and Configuration

By default, records are appended to `.git-weld.log` in the driver's working directory (which is the top of the working tree when Git runs the merge driver).

| CLI Flag | Environment Variable | Default | Meaning |
|----------|----------------------|---------|---------|
| `--log-path <PATH>` | `WELD_LOG_PATH` | `.git-weld.log` | Override the destination log path (relative to working directory or absolute). |
| `--log-max-bytes <BYTES>` | `WELD_LOG_MAX_BYTES` | `10485760` (10 MiB) | Maximum file size before rotating to `<log-path>.1`. Set to `0` to disable rotation. |

Missing parent directories for a custom `--log-path` are created automatically.

## Record Types

### Decision Record

One line is appended for every chunk that received a decision (from the provider or the decision cache):

```json
{"time":"2026-10-12T14:42:27Z","file":"src/lib.rs","chunk":2,"items":["impl Counter > fn get"],"lines":{"start":9,"end":19},"provider":"jev","decision":"Manual","confidence":0.72,"reason":"jev-1.13.0 chose Manual (probabilities: Manual 0.72, TakeOurs 0.2, TakeTheirs 0.08)","resolved":false,"cached":false}
```

| Field | Description |
|-------|-------------|
| `time` | UTC timestamp formatted as RFC 3339 (for example, `2026-10-12T14:42:27Z`). |
| `file` | Logical path of the merged file (`%P`). |
| `chunk` | 1-based chunk index within the file. |
| `items` | Item paths included in the chunk (such as `["impl Counter > fn get"]`). |
| `lines` | 1-based inclusive line range (`{"start": N, "end": M}`) in the merged file: the chosen side's code when `resolved` is `true`, or the conflict markers otherwise (`null` if empty). |
| `provider` | Provider name that produced the decision. |
| `decision` | `TakeOurs`, `TakeTheirs`, or `Manual`. |
| `confidence` | Number in `[0, 1]`. |
| `reason` | Provider explanation (typically naming the answering model and option probabilities). |
| `resolved` | `true` if `git-weld` replaced the chunk with the chosen side's code; `false` otherwise (including dry-run mode and syntax rollbacks). |
| `cached` | `true` when the decision was served from `<git-common-dir>/git-weld/cache`. |

### Combined-Item Record

When both sides changed the same item in non-overlapping lines (so the line merge combined them without calling a model), `git-weld` appends a combined-item record:

```json
{"time":"2026-10-12T14:42:27Z","kind":"combined","file":"src/lib.rs","item":"fn alpha","divergence":"BothModified","lines":{"start":1,"end":6},"note":"both sides changed fn alpha, but the edits do not overlap, so they were merged line by line"}
```

Possible `divergence` values:

- `BothModified`
- `BothAdded`
- `ModifiedInOursDeletedInTheirs`
- `DeletedInOursModifiedInTheirs`

## Append-Only Semantics and Rotation

- Records are **only ever appended** in a single write per file invocation. When multiple records exist for the same `(file, chunk)` pair, the newest record is the one that applies.
- When appending a batch would push the log file over `--log-max-bytes`, the existing log is rotated to `<log-path>.1` before writing the new records. (If the file does not exist yet or is empty, no rotation happens.)
- Empty batches never create `.git-weld.log`.
- **Symlink protection.** `git-weld` refuses to write to or rotate through a symbolic link (`InvalidInput`), preventing accidental writes outside the intended path.
- **Advisory failures.** If the log cannot be written, `git-weld` prints a warning on stderr and never alters the merged file or exit code.

## Practical `jq` Recipes

List all unresolved chunks from the latest merge log:

```sh
jq -c 'select(.kind != "combined" and .resolved == false) | {file, chunk, items, lines, decision, confidence, reason}' .git-weld.log
```

Show cache hit rate:

```sh
jq -s 'map(select(.kind != "combined")) | {total: length, cached: map(select(.cached)) | length}' .git-weld.log
```

List non-overlapping diverged items that deserve a quick manual sanity check:

```sh
jq -c 'select(.kind == "combined") | {file, item, divergence, lines}' .git-weld.log
```

## Summarizing with `git-weld report`

For a built-in deduplicated summary (with automatic Git unmerged-file detection and Markdown escaping suitable for pull request comments), run `git-weld report`:

```sh
# Markdown summary scoped to records at or after a UTC RFC 3339 timestamp
git-weld report --since 2026-12-27T00:00:00Z

# Machine-readable JSON summary (treating a missing log as empty)
git-weld report --allow-missing --format json
```

See [GitHub Actions](github-actions.md) for automated PR conflict analysis using `git-weld report`.
