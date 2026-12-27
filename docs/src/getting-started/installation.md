# Installation

`git-weld` ships as a single native binary with bundled `tree-sitter` grammars and a bundled SQLite engine. Choose the installation method that best fits your platform and whether you want stable releases or prerelease (`-rc.N`) builds.

## Option 1: Checksum-Verified Install Script

Each GitHub Release attaches `install.sh` (Linux and macOS, strict POSIX `sh`) and `install.ps1` (Windows PowerShell) along with `SHA256SUMS`. Both scripts verify the downloaded archive's SHA-256 digest before extracting and installing.

On Linux or macOS (defaults to the latest stable release and `~/.local/bin`; Linux defaults to static `musl` builds for broad distro compatibility):

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/giripriyadarshan/git-weld/releases/latest/download/install.sh | sh
```

To pin a version (including a prerelease), change the install directory, or pick a `gnu` Linux build:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/giripriyadarshan/git-weld/releases/download/v<version>/install.sh \
  | sh -s -- --version v<version> --install-dir ~/.local/bin
# Optional: --target x86_64-unknown-linux-gnu
```

Equivalent environment variables are `GIT_WELD_VERSION`, `GIT_WELD_INSTALL_DIR`, and `GIT_WELD_TARGET`.

On Windows (PowerShell; defaults to `%LOCALAPPDATA%\Programs\git-weld\bin`):

```powershell
irm https://github.com/giripriyadarshan/git-weld/releases/latest/download/install.ps1 | iex
```

To pin a version or custom directory, download and invoke the script directly:

```powershell
Invoke-WebRequest -Uri https://github.com/giripriyadarshan/git-weld/releases/download/v<version>/install.ps1 -OutFile install.ps1
.\install.ps1 -Version v<version> -InstallDir "$env:LOCALAPPDATA\Programs\git-weld\bin"
```

Note that `releases/latest` resolves only after a stable (non-prerelease) tag is published.

## Option 2: Homebrew (macOS and Linux)

Stable releases publish to the `giripriyadarshan/homebrew-tap` tap (macOS ARM/Intel and 64-bit Linux `musl`):

```sh
brew install giripriyadarshan/tap/git-weld
```

Prerelease tags (`-rc.N`) do not update the tap.

## Option 3: Scoop (Windows)

Stable releases publish to the `giripriyadarshan/scoop-bucket` bucket (`x86_64` and `aarch64`):

```powershell
scoop bucket add git-weld https://github.com/giripriyadarshan/scoop-bucket
scoop install git-weld
```

Prerelease tags (`-rc.N`) do not update the bucket.

## Option 4: Prebuilt Binary via `cargo-binstall`

If you have [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall) installed:

```sh
cargo binstall git-weld
```

To install a prerelease build directly from the GitHub repository before it is promoted on crates.io:

```sh
cargo binstall --git https://github.com/giripriyadarshan/git-weld git-weld
```

`crates/git-weld/Cargo.toml` defines `[package.metadata.binstall]` pointing at GitHub Release archives, so `cargo-binstall` downloads the matching platform archive without compiling Rust or C dependencies.

## Option 5: Debian (`.deb`) and RPM (`.rpm`) Packages

Every `v*` release publishes `.deb` and `.rpm` packages for `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` on the [GitHub Releases page](https://github.com/giripriyadarshan/git-weld/releases).

Verify the download against `SHA256SUMS`, then install with your system package manager:

```sh
# Debian / Ubuntu:
sha256sum --ignore-missing -c SHA256SUMS
sudo dpkg -i git-weld_<version>-1_<arch>.deb

# Fedora / RHEL / openSUSE:
sha256sum --ignore-missing -c SHA256SUMS
sudo rpm -Uvh git-weld-<version>-1.<arch>.rpm
```

## Option 6: Nix Flake

The repository ships a `flake.nix` providing `packages.default` and `devShells.default` (no `cmake` or OpenSSL required; use a `nixpkgs` channel with Rust 1.90 or newer):

```sh
# Run without installing:
nix run github:giripriyadarshan/git-weld -- --version

# Install into your profile:
nix profile install github:giripriyadarshan/git-weld

# Enter a development shell (rustc, cargo, clippy, rustfmt, cargo-audit, git, mdbook):
nix develop github:giripriyadarshan/git-weld
```

## Option 7: Direct Download from GitHub Releases

Every `v*` tag triggers `.github/workflows/release.yml` to build, attest, verify, and publish release archives plus SHA-256 checksums for these 8 targets:

| Target | Archive Format | Extra Packages |
|--------|----------------|----------------|
| `x86_64-unknown-linux-gnu` | `.tgz` | `.deb`, `.rpm` |
| `x86_64-unknown-linux-musl` | `.tgz` | |
| `aarch64-unknown-linux-gnu` | `.tgz` | `.deb`, `.rpm` |
| `aarch64-unknown-linux-musl` | `.tgz` | |
| `aarch64-apple-darwin` | `.tgz` | |
| `x86_64-apple-darwin` | `.tgz` | |
| `x86_64-pc-windows-msvc` | `.zip` | |
| `aarch64-pc-windows-msvc` | `.zip` | |

Download the archive matching your platform alongside `SHA256SUMS` from the [GitHub Releases page](https://github.com/giripriyadarshan/git-weld/releases), verify the checksum (and optionally the GitHub build provenance attestation), and place the binary on your `PATH`.

On Linux:

```sh
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf git-weld-x86_64-unknown-linux-musl-v<version>.tgz
install -m 0755 git-weld-x86_64-unknown-linux-musl-v<version>/git-weld ~/.local/bin/git-weld
```

On macOS:

```sh
shasum -a 256 --ignore-missing -c SHA256SUMS
tar -xzf git-weld-aarch64-apple-darwin-v<version>.tgz
install -m 0755 git-weld-aarch64-apple-darwin-v<version>/git-weld ~/.local/bin/git-weld
```

On Windows (PowerShell):

```powershell
Get-FileHash .\git-weld-x86_64-pc-windows-msvc-v<version>.zip -Algorithm SHA256
Expand-Archive .\git-weld-x86_64-pc-windows-msvc-v<version>.zip -DestinationPath .
```

Compare the printed hash against the matching entry in `SHA256SUMS`, then move `git-weld.exe` into a directory on your `PATH`.

To verify SLSA build provenance with the [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify git-weld-x86_64-unknown-linux-musl-v<version>.tgz \
  --repo giripriyadarshan/git-weld
```

## Option 8: Build from Source

### Prerequisites

- **Rust 1.90 or newer** (Rust Edition 2024, required by `tree-sitter`).
- **A C compiler** (such as `gcc` or `clang`, or MSVC Build Tools on Windows), because `ring`, bundled `rusqlite`, and the bundled `tree-sitter` grammars compile C code. `cmake` is not required because TLS uses `rustls` with `ring`.
- **Git**, required for repository integration, decision cache location lookup, and `git-weld eval`.

### Install from a Local Checkout

```sh
git clone https://github.com/giripriyadarshan/git-weld.git
cd git-weld
cargo install --path crates/git-weld --locked
```

### Install from crates.io

```sh
cargo install git-weld --locked
```

## Verify Your Installation

Ensure Cargo's binary directory (typically `~/.cargo/bin`) or your custom install location is on `PATH`, then run:

```sh
git-weld --version
git-weld --help
```

Next, follow the [Quickstart](quickstart.md) to register `git-weld` in a repository and run your first semantic merge.
