# Manual and Mock Providers

These two built-in providers require no network access and no API keys.

## `manual` (Default)

The **manual provider** (`manual`) skips model evaluation completely:

- Runs the in-memory `LineMerge`.
- Clean merges exit `0` (and still emit combined-item notes when applicable).
- Conflicted files leave standard diff3 conflict markers for **manual resolution** (exit code `1`).
- No decisions are written to `.git/git-weld/cache` or `.git-weld.log` decision entries.

Use `manual` when you want deterministic line-merge behavior with AST-based combined-item notes, or when running `git-weld eval --provider manual` to inspect historical conflict ground truth without spending model calls.

## `mock` (Offline Tests and Tooling)

The `mock` provider returns decisions directly from the `WELD_MOCK_DECISION` environment variable. It is ideal for automated tests, CI checks, and verifying editor integrations against `.git-weld.log` without network calls.

### Single Decision for Every Chunk

Pass one JSON decision object to apply the same decision to every decidable chunk in a file:

```sh
WELD_PROVIDER=mock \
WELD_MOCK_DECISION='{"decision":"TakeOurs","confidence":0.99,"reason":"test fixture"}' \
git-weld -o base.rs -a ours.rs -b theirs.rs -p src/lib.rs
```

### One Decision per Chunk

Pass a JSON array matching the exact number of decidable chunks in the file:

```sh
WELD_PROVIDER=mock \
WELD_MOCK_DECISION='[
  {"decision":"TakeOurs","confidence":0.98,"reason":"first chunk"},
  {"decision":"Manual","confidence":0.70,"reason":"second chunk"}
]' \
git-weld -o base.rs -a ours.rs -b theirs.rs -p src/lib.rs
```

### Validation and Caching Rules

- Every decision object is validated against the same strict rules as real providers (`Decision::json_schema()`): unknown fields, unknown actions, missing fields, or confidences outside `[0, 1]` fail with `ProviderError::InvalidResponse` and fall back to manual resolution.
- If `WELD_MOCK_DECISION` is an array whose length does not match the decidable chunk count, the evaluation fails and keeps conflict markers.
- `mock` returns `cache_key() == None`, so mock decisions are never read from or written to `.git/git-weld/cache`.
