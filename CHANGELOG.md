# Changelog

All notable changes to `git-weld` are documented in this file.

## [0.1.0] - 2026-12-29

### Features

- Add GitHub Marketplace metadata, attestation auth fix, and dogfooding workflows (e7d848d)

## [0.1.0-rc.6] - 2026-12-28

### Bug Fixes

- Fix nFPM GPG signature config in release workflow (3702884)

## [0.1.0-rc.5] - 2026-12-27

### Bug Fixes

- Fix provider error variants, schemas, wire formats, and runtime reuse (f905917)
- Fix JS/TS/TSX default exports, decorator trivia, and extends references (2acc6e6)

### CI and Packaging

- Deploy mdBook documentation to GitHub Pages (e381389)

### Documentation

- Add mdBook user guide, provider guides, and reference (02af494)
- Revamp README, update CONTRIBUTING, and extend docs tests (6221888)

### Features

- Add Kani formal verification suite, CI job, and ADR-0004 (2aa469d)
- Add multi-channel packaging, installers, flake, and ADR-0005 (b493851)
- Add git-weld report subcommand and GitHub Actions integration (e5a8f07)

### Miscellaneous

- Merge pull request #13 from giripriyadarshan/t3/d288a06f (5f1cfbe)
- Merge commit '2acc6e6' into t3/22ca1fbd (4dd3cf2)
- Improve eval accuracy and init/doctor UX (57c09af)
- Merge commit '57c09af' into t3/22ca1fbd (7dfd90c)
- Update provider overview for gemini-choice-v2 and Clef chunk limit (d72e6e3)
- Merge commit 'd72e6e3' into t3/22ca1fbd (88d05a9)
- Harden crate metadata, switch rustls to ring, expand CI matrix, and fix doc drift (c4d62a0)
- Merge commit 'c4d62a0' into t3/22ca1fbd (393ca12)
- Reuse one Tokio runtime across eval_repo file evaluations (2e833ba)
- Merge commit '2e833ba' into t3/22ca1fbd (443c90c)
- Merge commit 'b493851' into t3/22ca1fbd (427991f)
- Align release packaging with shared multi-platform repos (f3eb65d)
- Use HOMEBREW_TAP_DEPLOY_KEY with token fallback in release workflow (e70328e)
- Update rotated GPG signing key fingerprint in installation docs (b426713)
- Merge pull request #14 from giripriyadarshan/t3/22ca1fbd (8b65cca)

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

