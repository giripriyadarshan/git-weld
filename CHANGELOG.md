# Changelog

All notable changes to `git-weld` are documented in this file.

## [0.1.0-rc.4] - 2026-12-22

### Bug Fixes

- Fix security audit by updating url (ecf2247)
- Update audited dependencies (5b54b3c)
- Fix security audit for yanked serde release (d05e3b4)

### Features

- Add Gemini, Clef, and OpenAI providers, Go/JS/TS support, CLI subcommands, and merge improvements (2daf616)

### Miscellaneous

- Absorb version line-and-byte coordinate translation into LineMerge (#7) (56037a8)
- Deepen AST analysis, chunking, semantic state, and syntax checks into SemanticMerge (#5) (8e4ee6b)
- Unify SystemOne HTTP protocol and trim detection across Jev and Ollama providers (#6) (70103aa)
- Deepen decision cache lookup, chunk subsetting, and miss recording into provider evaluation (#8) (177e450)
- Deepen crate root into run_driver seam and shrink main.rs to CLI parsing (#9) (ad35df1)
- Resolve post-deepening code review findings across semantic, provider, and driver seams (285ef87)
- Cargo lock (c57aa6b)
- Merge pull request #10 from giripriyadarshan/fix/security-audit-url-2.5.9 (7e52e66)
- Merge pull request #11 from giripriyadarshan/fix/security-audit-dependencies (dcd1500)
- Merge pull request #12 from giripriyadarshan/fix/yanked-serde-audit (77802c3)

## [0.1.0-rc.3] - 2026-10-29

### Features

- Add dependency security audit gates and remediate lockfile advisories (a69f924)

### Miscellaneous

- Update jsonschema and rusqlite workspace dependencies (d215dbc)

## [0.1.0-rc.2] - 2026-10-29

### Features

- Add git-cliff changelog and GitHub Release notes workflow (8ec9640)
- Add cargo-release configuration and ADR-0003 guardrail tests (662fd27)

## [0.1.0-rc.1] - 2026-10-29

### Documentation

- Add domain glossary and architecture decision records (b7732b8)
- Add CONTRIBUTING.md, CODING_STANDARDS.md, and update README (4cec695)

### Features

- Add line merge, AST chunking, and hoisted signature state (3625446)
- Implement chunked resolution, SQLite cache, Ollama provider, and log (dffb4a1)
- Add cargo-binstall release packaging workflow and metadata (c54b499)

