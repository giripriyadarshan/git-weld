# Git Integration

`git-weld` integrates with Git through Git's custom merge driver mechanism (`merge.<name>.*` in repository-local config plus `merge=git-weld` attributes).

## Automatic Setup with `git-weld init`

Run `git-weld init` inside a Git repository to write local config, `.gitattributes` entries, and exclude rules:

```sh
git-weld init --provider ollama --threshold 0.95 --extensions rs,py,go,ts,tsx
```

| Flag | Effect |
|------|--------|
| `--provider <NAME>` | Appends `--provider <NAME>` to `merge.git-weld.driver`. Must match a supported provider name (case-insensitive: `clef`, `gemini`, `jev`, `manual`, `mock`, `ollama`, `openai`). |
| `--threshold <FLOAT>` | Appends `--threshold <FLOAT>` to `merge.git-weld.driver` (must be in `(0, 1]`). |
| `--extensions <LIST>` | Comma-separated file extensions to add to `.gitattributes` or `<git-common-dir>/info/attributes` (leading dots optional). Defaults to all 11 supported extensions: `rs,py,go,js,jsx,mjs,cjs,ts,tsx,mts,cts`. |
| `--local-attributes` | Writes `merge=git-weld` entries to `<git-common-dir>/info/attributes` instead of `.gitattributes` (creating `info/` if missing). Conflicts with `--no-gitattributes`. |
| `--no-gitattributes` | Skips creating or editing `.gitattributes`. Conflicts with `--local-attributes`. |
| `--no-exclude` | Skips adding `.git-weld.log` and `.git-weld.log.1` to `<git-common-dir>/info/exclude`. |

Running `git-weld init` again is idempotent: existing matching lines in `.gitattributes`, `<git-common-dir>/info/attributes`, and `info/exclude` are not duplicated.

## Manual Git Configuration

If you prefer to configure Git manually:

```sh
git config --local merge.git-weld.name "git-weld Semantic Merge Driver"
git config --local merge.git-weld.driver \
  'git-weld -o %O -a %A -b %B -p %P -l %L --base-label %S --ours-label %X --theirs-label %Y'
git config --local merge.git-weld.recursive binary
```

### Git Placeholder Mapping

Git substitutes and shell-quotes these placeholders when invoking the driver:

| Placeholder | CLI Flag | Meaning |
|-------------|----------|---------|
| `%O` | `-o`, `--base` | Temporary file containing the common ancestor (`base`). |
| `%A` | `-a`, `--ours` | Temporary file containing our version (`ours`) and the output path Git reads back. |
| `%B` | `-b`, `--theirs` | Temporary file containing their version (`theirs`). |
| `%P` | `-p`, `--path` | Logical working-tree path used to choose the `tree-sitter` grammar and populate diagnostics and `.git-weld.log`. |
| `%L` | `-l`, `--marker-size` | Conflict marker length configured in Git (default `7`). |
| `%S` | `--base-label` | Diff3 label for the base section. |
| `%X` | `--ours-label` | Diff3 label for our section. |
| `%Y` | `--theirs-label` | Diff3 label for their section. |

### Why `recursive = binary` Matters

During a recursive merge with multiple merge bases (criss-cross merges), Git synthesizes an internal virtual common ancestor before merging the two sides. Setting:

```sh
git config --local merge.git-weld.recursive binary
```

keeps those internal common-ancestor merges out of `git-weld`, preventing unnecessary model calls and preserving standard deterministic Git ancestor construction.

## Choosing Which Files Use `git-weld`

### Tracked `.gitattributes`

To opt a repository into all 11 default extensions:

```gitattributes
*.rs merge=git-weld
*.py merge=git-weld
*.go merge=git-weld
*.js merge=git-weld
*.jsx merge=git-weld
*.mjs merge=git-weld
*.cjs merge=git-weld
*.ts merge=git-weld
*.tsx merge=git-weld
*.mts merge=git-weld
*.cts merge=git-weld
```

You can scope the driver to specific directories:

```gitattributes
src/**/*.rs merge=git-weld
```

### Personal Per-Repository Attributes (No Diff to Tracked Files)

If your team does not track `merge=git-weld` in `.gitattributes`, run:

```sh
git-weld init --local-attributes
```

This writes the `merge=git-weld` entries to `<git-common-dir>/info/attributes` (creating `info/` if missing), which works for both standard repositories and linked worktrees without touching tracked files. To manage attribute entries manually instead, pass `--no-gitattributes` and edit `.git/info/attributes` directly.

Verify which driver Git selects for a file:

```sh
git check-attr merge src/lib.rs
# Expected: src/lib.rs: merge: git-weld
```

## Keeping the Decision Log Out of Commits

`git-weld` appends decision records to `.git-weld.log` in the working directory and rotates it to `.git-weld.log.1` when it exceeds `--log-max-bytes` (default `10485760` bytes).

- `git-weld init` automatically appends `.git-weld.log` and `.git-weld.log.1` to `<git-common-dir>/info/exclude`, which keeps them untracked locally without modifying `.gitignore`.
- If you share `git-weld` across a team, you can also add `.git-weld.log` and `.git-weld.log.1` to the repository's `.gitignore`.

## Git Operations and Linked Worktrees

Because Git routes three-way content merges through the configured merge driver, `git-weld` runs during:

- `git merge`
- `git rebase`
- `git cherry-pick`
- `git stash pop`

### Linked Worktrees

`git-weld` resolves the shared Git directory via `git rev-parse --git-common-dir`. In linked `git worktree` checkouts:

- The SQLite decision cache (`<git-common-dir>/git-weld/cache`) is shared automatically across all worktrees of the repository.
- `git-weld init` updates `<git-common-dir>/info/exclude` so `.git-weld.log` is excluded across worktrees.
- Local `.git/config` merge driver settings apply to all worktrees sharing that repository.

### Note for Repository Clones

Merge driver configuration lives in `.git/config`, which Git does not track or clone. Each developer or CI environment that clones a repository with `merge=git-weld` in `.gitattributes` must install `git-weld` and run `git-weld init` (or the manual `git config --local` commands) once. Without that local config, Git gracefully falls back to its built-in text merge driver.

## Development Checkouts

When working inside the `git-weld` repository itself, you can point a repository-local driver at `cargo run` in `.git/config` instead of installing a global binary. That local entry is not committed, so cloned repositories still use the registration steps above.
