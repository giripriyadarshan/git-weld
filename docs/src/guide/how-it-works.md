# How a Merge Runs

Every invocation of `git-weld` executes the same deterministic, fail-safe pipeline inside `git_weld::run_driver`:

```text
  %O (base), %A (ours), %B (theirs), %P (path)
                    |
                    v
        1. In-memory LineMerge
         (histogram diff, like git merge-file)
          |                        |
     no conflicts              conflicts
          |                        |
          v                        v
  Write merged %A        2. SemanticMerge::analyze
  (optional clean          (tree-sitter parse of all 3 versions,
   combined-item note       chunk widening, reference collection,
   if <= 512 KiB)           same-file signature hoisting)
          |                        |
          v                        v
       Exit 0            3. Decision Cache lookup
                            (<git-common-dir>/git-weld/cache)
                            |                 |
                       cache hit         cache miss
                            |                 |
                            |                 v
                            |       4. SystemOneProvider::evaluate
                            |          (single batched request;
                            |           priority signature trimming)
                            |                 |
                            +--------+--------+
                                     v
                         5. Confidence gate (> threshold)
                            & SemanticMerge::resolve_with_labels
                            (stitching, syntax check, selective rollback)
                                     |
                                     v
                         6. Atomic write to %A (preserving permissions)
                            Append .git-weld.log (JSON Lines + rotation)
                            Emit stderr diagnostics
                                     |
                                     v
                      0 if no markers left, else 1
                  (2 on I/O or CLI errors; %A untouched)
```

## Stage 1: In-Memory Line Merge

`LineMerge` reads `base`, `ours`, and `theirs` and merges them in memory by lines using `similar`'s histogram diff algorithm, matching Git's own default merge behavior:

- Edits that do not overlap combine cleanly.
- Identical edits on both sides count once.
- When there are no conflicts, `git-weld` writes `%A` atomically and exits `0` without loading or contacting any provider.

### Clean-Merge Combined-Item Notes

Even when a merge is conflict-free at the line level, two sides may have edited different lines of the same function or class in ways that clash semantically. When both sides modified the file differently and all three versions are at most `512 KiB` (`MAX_CLEAN_ANALYZE_BYTES`), `git-weld` runs AST analysis to report diverged items:

```text
git-weld: note: both sides changed fn alpha, but the edits do not overlap, so they were merged line by line
```

These notes are also appended to `.git-weld.log` with `"kind": "combined"`. Formatting-only edits (whitespace, indentation, line breaks, spacing inside comments, line endings, and optional trailing commas) and identical edits are ignored when detecting diverged items. String, character, template, regex, and rune literals are compared exactly.

## Stage 2: AST Analysis, Chunk Widening, and Signature Hoisting

When conflicts remain after the line merge, `SemanticMerge::analyze` parses all three versions with `tree-sitter`, selecting the grammar from `%P`'s extension (see [Supported Languages](languages.md)).

### Chunk Widening

Each line conflict is widened to the smallest enclosing syntactic items across `base`, `ours`, and `theirs`:

- A conflict inside a function widens to cover that entire function.
- A conflict spanning two adjacent items covers both items together.
- Multiple conflicts inside the same item share one chunk.
- Members of containers (Rust `impl`, `trait`, `mod`, and `extern` blocks; Python `class` definitions; JS/TS `class` and `namespace` declarations) are chunked individually unless a conflict touches the container header or delimiters.
- Leading comments, doc comments, attributes, and decorators stay attached to their item.
- A conflict outside every item (for example, a trailing comment at the end of a file) produces a non-decidable chunk: no model is called for it, and it keeps its conflict markers.

### Same-File Signature Hoisting

To give a provider enough type and API context without sending the entire repository, a `tree-sitter` query collects types, traits, classes, interfaces, functions, and methods referenced by each chunk within the same file (see [ADR-0001](../architecture/adr-0001.md)).

- Hoisted signatures include the declaration header and member signatures one level deep, with executable bodies omitted.
- When a chunk sits inside a container and calls a method name shadowed by a sibling method in the same enclosing container, the enclosing container's method signature is preferred.
- If a hoisted signature is identical across `base`, `ours`, and `theirs`, it is sent once under `signature`. If it changed across versions, the `base`, `ours`, and `theirs` signatures are sent separately.
- Rust `Self` references inside an `impl` block resolve to the implemented type name.

## Stage 3: Decision Cache Lookup

Before calling a provider (unless `--no-cache` / `WELD_NO_CACHE` is set, or the provider opts out like `mock`), `evaluate_with_cache` computes a SHA-256 key for each decidable chunk from:

- Cache key version (`git-weld-cache-v1`)
- Provider identity (`provider:configured_model:prompt_revision`)
- Language
- Normalized `base`, `ours`, and `theirs` code of the chunk (in order)
- Hoisted signatures referenced by that chunk

Cache hits are reused immediately with `cached: true`. Only cache misses are sent to the provider. If the provider fails on the missed chunks, already-cached hits in the same file are still preserved. See [Decision Cache](decision-cache.md) for storage, TTL, and management details.

## Stage 4: Single Batched Provider Evaluation and Signature Trimming

All uncached decidable chunks in a file are sent to the configured provider in a single batched evaluation (one HTTP request for `gemini`, `clef`, `jev`, `ollama`, and `openai`).

Each provider enforces a serialized request byte limit (`128 KiB` for `jev`, `ollama`, and `clef`; `256 KiB` for `openai`; `512 KiB` for `gemini`, plus a 1,000-chunk cap on Gemini). When hoisted signatures push the request over the limit, `trim_and_encode` drops signatures in this priority order until the payload fits:

1. **Un-fittable signatures first** (largest signature whose serialized size alone exceeds the remaining budget after stripping all signatures).
2. **Unchanged non-type signatures** (functions, constants, variables, and similar items identical across all three versions).
3. **Unchanged type/container signatures** (`struct`, `enum`, `union`, `trait`, `impl`, `class`, `interface`, `type`, `namespace`).
4. **Changed signatures last** (signatures that differ across `base`, `ours`, and `theirs`), retained longest.

Within each tier, ties are broken by dropping the largest serialized signature first. Whenever at least one signature is trimmed, the provider returns `Evaluation { trimmed: true, .. }`, and `evaluate_with_cache` never writes those trimmed-context decisions to the cache.

If the chunk bodies alone exceed the byte limit even with zero signatures, evaluation fails with `ProviderError::TooLarge` and all uncached chunks fall back to manual resolution.

## Stage 5: Confidence Gate, Stitching, and Selective Rollback

Unless `--dry-run` / `WELD_DRY_RUN` is active, a chunk is auto-resolvable only when:

- Its decision is `TakeOurs` or `TakeTheirs` (never `Manual`), and
- Its confidence is **strictly greater than** `--threshold` (default `0.95`).

`SemanticMerge::resolve_with_labels` replaces each auto-resolvable chunk with the chosen side's exact code and keeps standard diff3 conflict markers on all other conflicts.

It then parses the stitched result with the file's `tree-sitter` grammar (plus a Python empty-block check, because Python forbids blocks containing no non-comment statements). If the stitched file does not parse:

1. `git-weld` isolates chunks that individually break syntax and rolls those chunks back to conflict markers.
2. If remaining chunks are mutually incompatible, it rolls back incompatible chunks or, if no safe subset can be isolated, rolls back every chunk in the file to conflict markers.
3. Diagnostics report exactly which chunk numbers kept conflict markers.

## Stage 6: Atomic Write, Markers, and Decision Log

- **Conflict markers** use diff3 format (`<<<<<<< HEAD`, `||||||| base`, `>>>>>>> theirs` by default), customizable via `--ours-label`, `--base-label`, and `--theirs-label` (matching `%X`, `%S`, `%Y`), and honor `%L` (`--marker-size`, default `7`, range `1..=65535`).
- **Line endings and trailing newlines.** Like Git, markers use CRLF when surrounding lines do and insert a missing final newline inside a conflict so markers always start on their own line.
- **Atomic replacement.** `write_output` writes to a `NamedTempFile` in the target directory, preserves the existing `%A` file permissions, and renames it into place.
- **Decision log.** Decision records and combined-item records are appended in JSON Lines format to `.git-weld.log` (or `--log-path` / `WELD_LOG_PATH`). Log errors are reported on stderr and never alter the merge output or exit code.

## Fail-Safe Fallback Matrix

| Condition | Result | Exit Code |
|-----------|--------|-----------|
| Clean line merge (no conflicts) | Writes merged `%A`; no model called | `0` |
| All conflicts resolved above threshold and stitched file parses | Writes merged `%A`; zero markers | `0` |
| Unsupported file extension | Keeps line-merge markers | `1` |
| Non-UTF-8 input in any version | Keeps line-merge markers | `1` |
| Syntax error in `base`, `ours`, or `theirs` (or empty Python block) | Keeps line-merge markers | `1` |
| Conflict outside every syntactic item | Keeps markers on that chunk; other chunks may still resolve | `1` |
| Unknown or unconfigured provider | Keeps line-merge markers | `1` |
| Refused connection, HTTP error, timeout, or request over size limit | Keeps markers on uncached chunks (cache hits preserved) | `1` |
| Schema-invalid response or wrong decision count | Keeps markers on uncached chunks | `1` |
| `Manual` decision or `confidence <= threshold` | Keeps markers on that chunk | `1` |
| `--dry-run` / `WELD_DRY_RUN=1` | Evaluates and logs, keeps all markers | `1` |
| Stitched file fails syntax check | Rolls back invalid/incompatible chunks (or all chunks) | `1` |
| Unreadable `%O`/`%A`/`%B`, unwritable `%A`, or invalid CLI args | Prints error on stderr; leaves `%A` untouched | `2` |
