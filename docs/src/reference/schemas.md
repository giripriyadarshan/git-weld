# Decision JSON Schema and Log Format

This page documents every stable JSON contract emitted or accepted by `git-weld`.

## Decision Object

Every provider returns one decision object per chunk:

```json
{"decision": "TakeOurs", "confidence": 0.98, "reason": "jev-1.13.0 chose TakeOurs (probabilities: Manual 0.01, TakeOurs 0.98, TakeTheirs 0.01)"}
```

### Draft 2020-12 JSON Schema (`Decision::json_schema()`)

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Decision",
  "description": "How to resolve one chunk of code that both sides of a merge changed.",
  "type": "object",
  "properties": {
    "decision": {
      "description": "Keep our version, keep their version, or leave the chunk to a person.",
      "type": "string",
      "enum": ["TakeOurs", "TakeTheirs", "Manual"]
    },
    "confidence": {
      "description": "How certain the decision is, from 0 to 1.",
      "type": "number",
      "minimum": 0,
      "maximum": 1
    },
    "reason": {
      "description": "Why the provider made this decision.",
      "type": "string"
    }
  },
  "required": ["decision", "confidence", "reason"],
  "additionalProperties": false
}
```

Deserializer rules match the schema exactly: sequence encodings, unknown fields, unknown actions, missing fields, and out-of-range confidences (including `NaN`) are rejected.

## `SemanticState` JSON

`SemanticState` is the neutral payload sent to JSON-based providers (`gemini`, `clef`, `jev`, `ollama`). `signatures` is omitted when empty, `changes` is omitted when absent, and a missing version (`base`, `ours`, or `theirs`) serializes as `null`:

```json
{
  "file": "src/counter.rs",
  "language": "Rust",
  "chunks": [
    {
      "items": ["impl Counter > fn get"],
      "summary": "Node type `function_item` `impl Counter > fn get` exists in base. Ours modified it. Theirs modified it differently.",
      "base": {
        "code": "/// Returns the value.\nfn get(&self) -> u32 {\n    self.value\n}"
      },
      "ours": {
        "code": "/// Returns the value.\nfn get(&self) -> u32 {\n    self.value + 1\n}",
        "changes": "@@ -1,4 +1,4 @@\n /// Returns the value.\n fn get(&self) -> u32 {\n-    self.value\n+    self.value + 1\n }"
      },
      "theirs": {
        "code": "/// Returns the value.\nfn get(&self) -> u32 {\n    self.value * 2\n}",
        "changes": "@@ -1,4 +1,4 @@\n /// Returns the value.\n fn get(&self) -> u32 {\n-    self.value\n+    self.value * 2\n }"
      }
    }
  ],
  "signatures": [
    {
      "item": "struct Counter",
      "signature": "struct Counter {\n    value: u32,\n}"
    }
  ]
}
```

When a hoisted signature differs across versions, `signature` is omitted and `base`, `ours`, and `theirs` fields are included individually (omitting versions where the item does not exist).

## `.git-weld.log` JSON Lines

### Decision Record

```json
{"time":"2026-10-12T14:42:27Z","file":"src/lib.rs","chunk":2,"items":["impl Counter > fn get"],"lines":{"start":9,"end":19},"provider":"jev","decision":"Manual","confidence":0.72,"reason":"jev-1.13.0 chose Manual (probabilities: Manual 0.72, TakeOurs 0.2, TakeTheirs 0.08)","resolved":false,"cached":false}
```

### Combined-Item Record

```json
{"time":"2026-10-12T14:42:27Z","kind":"combined","file":"src/lib.rs","item":"fn alpha","divergence":"BothModified","lines":{"start":1,"end":6},"note":"both sides changed fn alpha, but the edits do not overlap, so they were merged line by line"}
```

## Cache Stats JSON

Output of `git-weld cache stats --json`:

```json
{
  "path": "/path/to/repo/.git/git-weld/cache",
  "total_entries": 42,
  "active_entries": 40,
  "expired_entries": 2,
  "size_bytes": 32768,
  "ttl_seconds": 2592000
}
```

## Eval Report JSON

Output of `git-weld eval --json` (`EvalReport`):

```json
{
  "provider": "jev",
  "threshold": 0.95,
  "commits_scanned": 50,
  "files_evaluated": 18,
  "chunks_evaluated": 31,
  "ground_truth": {
    "take_ours": 11,
    "take_theirs": 9,
    "manual": 11
  },
  "auto_resolved": 14,
  "true_positives": 13,
  "false_positives": 1,
  "auto_resolve_rate": 0.45161290322580644,
  "precision": 0.9285714285714286,
  "recall_single_side": 0.65,
  "false_positive_rate": 0.03225806451612903,
  "provider_errors": 0,
  "total_eval_ms": 6420,
  "calibration": [
    { "label": "[0.0, 0.5)", "count": 2, "correct": 1 },
    { "label": "[0.5, 0.8)", "count": 6, "correct": 4 },
    { "label": "[0.8, 0.95]", "count": 9, "correct": 7 },
    { "label": "(0.95, 1.0]", "count": 14, "correct": 13 }
  ],
  "samples": [
    {
      "commit": "abc1234",
      "file": "src/lib.rs",
      "items": ["fn alpha"],
      "ground_truth": "TakeOurs",
      "predicted": "TakeOurs",
      "confidence": 0.98,
      "auto_resolved": true,
      "correct": true,
      "cached": false
    }
  ]
}
```

## Merge Report JSON

Output of `git-weld report --format json` (`MergeReport`):

```json
{
  "total_chunks": 2,
  "resolved_chunks": 1,
  "unresolved_chunks": 1,
  "cached_chunks": 0,
  "files_decided": 2,
  "combined_items_count": 1,
  "all_resolved": false,
  "unmerged_files": ["Cargo.lock", "src/manual.rs"],
  "unlogged_unmerged_files": ["Cargo.lock"],
  "decisions": [
    {
      "time": "2026-12-27T12:00:00Z",
      "file": "src/lib.rs",
      "chunk": 1,
      "items": ["fn alpha"],
      "lines": { "start": 1, "end": 3 },
      "provider": "jev",
      "decision": "TakeOurs",
      "confidence": 0.98,
      "reason": "jev-1.13.0 chose TakeOurs",
      "resolved": true,
      "cached": false
    }
  ],
  "combined_items": [
    {
      "time": "2026-12-27T12:00:00Z",
      "file": "src/shared.rs",
      "item": "fn shared",
      "divergence": "BothModified",
      "lines": { "start": 1, "end": 6 },
      "note": "both sides changed fn shared, but the edits do not overlap, so they were merged line by line"
    }
  ]
}
```
