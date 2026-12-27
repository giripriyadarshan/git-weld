# Troubleshooting and Diagnostics

When `git-weld` leaves conflicts for manual resolution or does not appear to run during a merge, start with `git-weld doctor`.

## Running `git-weld doctor`

Check your Git installation, `git-weld` availability on `PATH`, repository setup (`merge.git-weld.driver`, `merge.git-weld.recursive = binary`), `.gitattributes` and `<git-common-dir>/info/attributes`, decision cache, and provider configuration:

```sh
git-weld doctor --provider ollama
```

To also send a synthetic one-chunk probe request to confirm endpoint reachability, authentication, and response schema parsing:

```sh
git-weld doctor --provider ollama --live
```

### Status Prefixes and Exit Codes

- `[ok]`: check passed.
- `[warn]`: non-fatal advisory (for example, `git-weld` not found on `PATH`, running outside a Git repository, `merge.git-weld.recursive` not set to `binary`, or no active `merge=git-weld` entry in `.gitattributes` or `<git-common-dir>/info/attributes`). Does not fail `doctor`.
- `[fail]`: blocking problem (for example, `git` missing on `PATH`, unreadable cache, invalid provider config, or failed `--live` probe). Written to stderr; `doctor` exits with code `1`.

When zero `[fail]` lines occur, `doctor` exits `0`.

## Common Issues and Fixes

### `git-weld` Never Runs During `git merge`

1. **Check the attribute binding:**
   ```sh
   git check-attr merge path/to/file.rs
   ```
   Expected output: `path/to/file.rs: merge: git-weld`. If it reports `unspecified`, add the extension to `.gitattributes` or `<git-common-dir>/info/attributes` (for example, with `git-weld init` or `git-weld init --local-attributes`).
2. **Check local merge driver config:**
   ```sh
   git config --local --get merge.git-weld.driver
   git config --local --get merge.git-weld.recursive
   ```
   Remember that `.git/config` is not cloned; run `git-weld init` once per clone. `merge.git-weld.recursive` should be `binary`.
3. **Verify `git-weld` is on `PATH`:** Git invokes the driver command in a non-interactive shell. Ensure `~/.cargo/bin` or your install directory is on `PATH` (`git-weld doctor` warns if `git-weld` cannot be resolved from `PATH`).
4. **Understand `recursive = binary`:** Internal common-ancestor merges during criss-cross merges intentionally bypass `git-weld`.

### Missing Credentials in GUI Git Clients or Editors

GUI Git clients and editors often do not load shell startup files (`.bashrc`, `.zshrc`). If `doctor --live` works in a terminal but merges fail in a GUI with `TYPESAFE_API_KEY is not set` (or similar):

- Launch the editor or Git client from a configured shell, or
- Configure the environment variable in your OS session manager / desktop environment (still keeping keys out of `.git/config`).

### Endpoint Rejected (HTTP vs HTTPS or Invalid URL)

Remote endpoints must use `https://`. Plain `http://` is accepted only for loopback hosts (`localhost`, `127.0.0.0/8`, or `::1`). URLs containing embedded userinfo (`user:pass@`), query strings (`?key=...`), or fragments (`#...`) are rejected with `ProviderError::Config`.

### Conflicts Kept for Manual Resolution Even with a Working Provider

Check stderr output and `.git-weld.log` for the exact reason:

- **Dry-run mode enabled:** Look for `dry-run mode enabled; keeping conflict markers for manual resolution` or unset `WELD_DRY_RUN`.
- **Confidence at or below threshold:** The gate is strictly greater than `--threshold`. Confidence `0.95` at threshold `0.95` leaves markers.
- **Chunk outside every item:** Comments or directives outside syntactic items are never sent to a model.
- **Unsupported extension or syntax error:** Verify the file extension is one of the 11 supported extensions and that `base`, `ours`, and `theirs` all parse cleanly (for Python, ensure no empty indented blocks).
- **Stitched result failed syntax verification:** `git-weld` rolls back invalid or mutually incompatible chunks and prints which chunk numbers kept markers.
- **Request over size limit:** Even after priority-based signature trimming, huge chunks can exceed the provider's byte limit (`128 KiB`, `256 KiB`, or `512 KiB`) or Gemini's 1,000-chunk cap.
- **Timeout:** Raise `--timeout` / `WELD_TIMEOUT` (up to `3600` seconds) for slow local models.

### Inspecting Recent Failures in `.git-weld.log`

```sh
tail -n 20 .git-weld.log | jq .
```

If `.git-weld.log` was not updated, check whether the driver emitted `git-weld: cannot write .git-weld.log: ...` on stderr (for example, if the target path is a directory or symlink).
