# Confidence Threshold and Dry-Run Mode

Two controls govern when `git-weld` is allowed to replace conflict markers automatically: the confidence threshold and dry-run mode.

## Confidence Threshold

By default, `AUTO_RESOLVE_THRESHOLD` is `0.95`. A chunk is resolved automatically only when:

1. The provider returns `TakeOurs` or `TakeTheirs` (never `Manual`), **and**
2. `confidence` is **strictly greater than** the threshold (`confidence > threshold`).

A confidence of **exactly** `0.95` with `--threshold 0.95` does **not** auto-resolve; the chunk keeps its conflict markers for manual resolution.

### Setting the Threshold

Choose the threshold with `--threshold` or `WELD_THRESHOLD` (the CLI flag takes precedence). Valid values are strictly greater than `0` and at most `1`:

```sh
# Stricter threshold (only very high certainty auto-resolves)
git-weld -o base.rs -a ours.rs -b theirs.rs -p src/lib.rs --threshold 0.98

# Per-shell override
export WELD_THRESHOLD=0.98

# Bake into the repository-local Git merge driver command
git-weld init --provider jev --threshold 0.98
```

### Calibrated vs Self-Assessed Confidence

- **Calibrated System One providers** (`gemini`, `clef`, `jev`, and System One models on `ollama`) return probability distributions and calibrated confidence scores. The default `0.95` threshold is designed as a conservative starting point for these backends.
- **Generative endpoints** (`openai`) report self-assessed confidence from a chat model, which is not guaranteed to be calibrated. Always benchmark with [`git-weld eval`](eval.md) and start in dry-run mode before lowering or trusting a threshold on an OpenAI-compatible model.

## Dry-Run Mode

Dry-run mode evaluates conflicts, prints what the provider would decide, consults and populates the decision cache, and appends records to `.git-weld.log`, while **never** replacing conflict markers in `%A`:

```sh
# For a single merge command
WELD_DRY_RUN=1 git merge feature-branch

# Standalone invocation
git-weld -o base.rs -a ours.rs -b theirs.rs -p src/lib.rs --provider jev --dry-run
```

In dry-run mode:

- Diagnostics include `git-weld: dry-run mode enabled; keeping conflict markers for manual resolution`.
- Every decision record in `.git-weld.log` has `"resolved": false`.
- Exit code is `1` whenever conflicts were present (since conflict markers remain), or `0` for clean merges.

Dry-run mode is the safest way to evaluate a new provider, model, or threshold on real conflicts before enabling automatic resolution.

## Boolean Environment Variable Parsing

Boolean flags driven by environment variables (`WELD_DRY_RUN` and `WELD_NO_CACHE`) accept these case-insensitive values (whitespace trimmed):

| Interpreted As | Accepted Values |
|----------------|-----------------|
| `false` | `""` (empty), `0`, `false`, `no`, `off` |
| `true` | `1`, `true`, `yes`, `on` |

Any other value exits with code `2` and an error message without modifying `%A`. Empty strings are treated as `false` so unset-style shell exports like `WELD_NO_CACHE=""` never break merges.
