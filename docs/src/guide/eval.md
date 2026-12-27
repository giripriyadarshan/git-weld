# Benchmarking with `eval`

`git-weld eval` replays historical two-parent merge commits in a Git repository, derives per-chunk ground truth against each committed merge result, and evaluates a configured provider to measure auto-resolution quality, precision, recall, false-positive rate, and confidence calibration.

## How Ground Truth Replay Works

For each two-parent merge commit matched by `--rev-range` (default `HEAD`, up to `--max-commits` commits):

1. Computes the merge base with `git merge-base <parent1> <parent2>`.
2. Finds supported files changed by both parents relative to the merge base (using `git -c core.quotepath=false diff --name-only -z` so non-ASCII, spaced, and special filenames are preserved accurately).
3. Loads `base`, `ours` (`parent1`), `theirs` (`parent2`), and `merged` blobs from Git history.
4. Runs `LineMerge` and skips files that merge cleanly without conflicts.
5. Runs `SemanticMerge::analyze`, derives per-chunk ground truth (`TakeOurs`, `TakeTheirs`, or `Manual`) against the committed `merged` blob, evaluates the decidable chunks through `provider::evaluate_with_cache`, and runs `SemanticMerge::resolve_with_labels` on candidate auto-resolutions so syntax-invalid or mutually incompatible chunks that roll back to conflict markers are not counted as auto-resolved.

No working-tree files are modified.

## Command Usage

Inspect repository ground truth offline without calling any model (using the default `manual` provider):

```sh
git-weld eval --repo . --max-commits 100
```

Benchmark a provider over a revision range:

```sh
git-weld eval --repo . --rev-range v0.1.0..HEAD --provider ollama --threshold 0.95
```

Emit full JSON output (including per-chunk `samples`) for spreadsheets or CI comparisons:

```sh
git-weld eval --provider jev --max-commits 50 --no-cache --json > eval-jev.json
```

### Flags

| Flag | Environment Variable | Default | Description |
|------|----------------------|---------|-------------|
| `--repo <PATH>` | | `.` | Git repository to scan. |
| `--rev-range <RANGE>` | | `HEAD` | Revision or range passed to `git rev-list --merges --parents`. |
| `--max-commits <N>` | | `50` | Maximum number of merge commits to inspect. |
| `--provider <NAME>` | `WELD_PROVIDER` | `manual` | Provider to benchmark (or `manual` for ground truth only). |
| `--threshold <FLOAT>` | `WELD_THRESHOLD` | `0.95` | Confidence threshold used for auto-resolution metrics (`(0, 1]`). |
| `--timeout <SECONDS>` | `WELD_TIMEOUT` | `10` | Time limit per file evaluation (`(0, 3600]`). |
| `--no-cache` | `WELD_NO_CACHE` | `false` | Bypass the SQLite decision cache during evaluation. |
| `--json` | | `false` | Print JSON (`EvalReport`) instead of a summary table. |

## Reading the Output

A table summary looks like:

```text
git-weld eval (provider: jev, threshold: 0.95)
commits scanned: 50, files evaluated: 18, chunks evaluated: 31
ground truth: TakeOurs=11, TakeTheirs=9, Manual=11
auto-resolved: 14 (45.2%), TP: 13, FP: 1, precision: 92.9%, single-side recall: 65.0%, FPR: 3.2%
provider errors: 0, total eval time: 6420 ms
calibration:
  [0.0, 0.5)    count=2    correct=1    accuracy=50.0%
  [0.5, 0.8)    count=6    correct=4    accuracy=66.7%
  [0.8, 0.95]   count=9    correct=7    accuracy=77.8%
  (0.95, 1.0]   count=14   correct=13   accuracy=92.9%
```

### Metric Definitions

| Metric | Formula / Meaning |
|--------|-------------------|
| `auto_resolve_rate` | `auto_resolved / chunks_evaluated` |
| `true_positives` (`TP`) | Auto-resolved chunks whose predicted action matches ground truth. |
| `false_positives` (`FP`) | Auto-resolved chunks whose predicted action does **not** match ground truth (the most costly error). |
| `precision` | `TP / auto_resolved` (`null` / `n/a` when `auto_resolved == 0`). |
| `recall_single_side` | `TP / (ground_truth.take_ours + ground_truth.take_theirs)` (`null` / `n/a` when no single-side chunks exist). |
| `false_positive_rate` (`FPR`) | `FP / chunks_evaluated`. |
| `provider_errors` | Number of file evaluations where the provider returned an error (cached chunks are still counted). |
| `total_eval_ms` | Cumulative wall-clock time spent in provider evaluations (milliseconds). |
| `calibration` | Exact prediction accuracy of raw provider predictions grouped into `[0.0, 0.5)`, `[0.5, 0.8)`, `[0.8, 0.95]`, and `(0.95, 1.0]` (recorded before syntax rollback). |

See [Schemas](../reference/schemas.md#eval-report-json) for the full `EvalReport` JSON shape.

## Practical Threshold Tuning

1. Run `git-weld eval --provider <name> --threshold 0.95 --json` once. Because decisions are cached unless `--no-cache` is passed, re-running with different thresholds (`0.90`, `0.95`, `0.98`, `0.99`) replays instantly from the cache.
2. Focus first on minimizing `false_positives` and keeping `precision` near 100% before optimizing `auto_resolve_rate`.
3. Pay special attention to the `(0.95, 1.0]` calibration bucket when comparing calibrated System One models against generative `openai` endpoints.
