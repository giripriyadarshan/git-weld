# Decision Cache

`git-weld` caches provider decisions in a bundled SQLite database so repeated merges, rebases, `git-weld eval` runs, and retries of unchanged conflicts return immediately without spending latency or API tokens. See [ADR-0002](../architecture/adr-0002.md) for the design rationale.

## Storage Location and Concurrency

The cache lives at:

```text
<git-common-dir>/git-weld/cache
```

Because `git-weld` locates `<git-common-dir>` with `git rev-parse --git-common-dir`:

- In a normal repository, the file is `.git/git-weld/cache`.
- In linked `git worktree` checkouts, every worktree shares the same database without polluting any working tree.
- Outside a Git repository, caching is disabled silently.

SQLite is opened in **WAL mode** (`PRAGMA journal_mode = WAL`) with a **1-second busy timeout**, allowing concurrent merge invocations across processes and editor integrations without exclusive lock failures.

## What Makes Up the Cache Key

For each decidable chunk, `cache::chunk_key` computes a SHA-256 digest over length-prefixed, domain-tagged fields:

1. Cache key schema version (`git-weld-cache-v1`).
2. Provider cache identity (`<provider>:<configured_model>:<prompt_revision>`).
3. File language (`Rust`, `Python`, `Go`, `JavaScript`, `TypeScript`, or `TSX`).
4. Chunk `base`, `ours`, and `theirs` normalized code (in that exact order).
5. All hoisted signatures referenced by that chunk (`item`, unified `signature`, or per-version `base`, `ours`, `theirs` signatures).

Intentional exclusions and invariants:

- **File paths and line numbers are excluded**, so a conflict moved to another line or file still hits the cache.
- **`ours` and `theirs` stay ordered**, so swapping the sides never reuses `TakeOurs` or `TakeTheirs` backwards.
- **Changes to the configured model or prompt revision invalidate old keys**, preventing stale decisions after upgrading models or prompts.
- **No source code is stored.** The SQLite `decisions` table stores only `(key, decision, confidence, reason, created_at)`.

## Expiration, Trimmed Context, and Error Handling

- **30-day TTL (`2592000` seconds).** Entries expire 30 days after creation so moving model aliases such as `jev-latest` or `gemini-decision-2` refresh periodically. Expired rows are ignored on reads and pruned automatically on writes.
- **Trimmed-context answers are never cached.** When hoisted signatures had to be trimmed to fit a provider's request byte limit (`Evaluation.trimmed == true`), `evaluate_with_cache` skips storing those decisions so degraded context never poisons future merges.
- **Providers can opt out.** `mock` returns `cache_key() == None` so test fixtures never touch the decision cache.
- **Partial cache hits are preserved.** In a multi-chunk file, only cache misses are sent to the provider. If the provider fails or times out on the misses, the cached chunks still keep their cached decisions.
- **Advisory failures never alter merges.** A corrupt, unreadable, or unwritable cache is treated silently as a miss.

## Managing the Cache

Use `git-weld cache` inside a Git repository:

```sh
# Human-readable statistics
git-weld cache stats

# Machine-readable JSON statistics
git-weld cache stats --json

# Remove expired entries
git-weld cache prune

# Delete every cached decision
git-weld cache clear
```

Sample output of `git-weld cache stats`:

```text
cache path: /path/to/repo/.git/git-weld/cache
total entries: 42
active entries: 40
expired entries: 2
size bytes: 32768
ttl seconds: 2592000
```

See [Schemas](../reference/schemas.md#cache-stats-json) for the JSON output format.

## Bypassing the Cache

Skip both reading and writing the cache for a single invocation with `--no-cache` or `WELD_NO_CACHE=1`:

```sh
WELD_NO_CACHE=1 git merge feature-branch
git-weld -o base.rs -a ours.rs -b theirs.rs -p src/lib.rs --provider jev --no-cache
```
