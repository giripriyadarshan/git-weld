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

Equivalent environment variables are `GIT_WELD_VERSION`, `GIT_WELD_INSTALL_DIR`, `GIT_WELD_TARGET`, and `GIT_WELD_VERIFY_ATTESTATION` (`1`/`true`/`yes`/`on`). Pass `--verify-attestation` to verify SLSA build provenance with `gh attestation verify` after mandatory SHA-256 verification.

On Windows (PowerShell; defaults to `%LOCALAPPDATA%\Programs\git-weld\bin`):

```powershell
irm https://github.com/giripriyadarshan/git-weld/releases/latest/download/install.ps1 | iex
```

To pin a version, custom directory, or verify build provenance, download and invoke the script directly:

```powershell
Invoke-WebRequest -Uri https://github.com/giripriyadarshan/git-weld/releases/download/v<version>/install.ps1 -OutFile install.ps1
.\install.ps1 -Version v<version> -InstallDir "$env:LOCALAPPDATA\Programs\git-weld\bin" -VerifyAttestation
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
scoop bucket add giripriyadarshan https://github.com/giripriyadarshan/scoop-bucket
scoop install git-weld
```

If you already added this bucket for `grafr`, run `scoop update && scoop install git-weld`. Prerelease tags (`-rc.N`) do not update the bucket.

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

## Option 5: Linux Repositories (APT, RPM, and Arch Linux)

Stable releases publish signed packages to the shared `giripriyadarshan/apt-repo`, `giripriyadarshan/rpm-repo`, and `giripriyadarshan/arch-repo` repositories (GPG signing key fingerprint `C0CD62BDFA1D478E12A9AE41EFC45376F3331ABD`). Every `v*` release (including prereleases) also attaches `.deb`, `.rpm`, and `.pkg.tar.zst` files directly on the [GitHub Releases page](https://github.com/giripriyadarshan/git-weld/releases).

### Debian / Ubuntu (APT)

```sh
sudo mkdir -p /usr/share/keyrings
curl -fsSL https://giripriyadarshan.github.io/apt-repo/public.gpg \
  | sudo gpg --dearmor -o /usr/share/keyrings/git-weld-archive-keyring.gpg
echo "deb [arch=$(dpkg --print-architecture) signed-by=/usr/share/keyrings/git-weld-archive-keyring.gpg] https://giripriyadarshan.github.io/apt-repo stable main" \
  | sudo tee /etc/apt/sources.list.d/git-weld.list
sudo apt-get update && sudo apt-get install -y git-weld
```

If you already configured `giripriyadarshan/apt-repo` for `grafr`, simply run `sudo apt-get update && sudo apt-get install -y git-weld`.

### Fedora / RHEL / openSUSE (RPM)

```sh
# Fedora / RHEL / Rocky / AlmaLinux (dnf)
sudo curl -fsSL https://giripriyadarshan.github.io/rpm-repo/git-weld.repo -o /etc/yum.repos.d/git-weld.repo
sudo dnf install -y git-weld

# openSUSE (zypper)
sudo rpm --import https://giripriyadarshan.github.io/rpm-repo/public.gpg
sudo zypper addrepo -f https://giripriyadarshan.github.io/rpm-repo/\$basearch git-weld
sudo zypper install -y git-weld
```

### Arch Linux (Pacman)

Add the signed Pacman repository (or reuse an existing `[grafr]` entry pointing at `https://giripriyadarshan.github.io/arch-repo/$arch`):

```sh
curl -fsSL https://giripriyadarshan.github.io/arch-repo/public.gpg | sudo pacman-key --add -
sudo pacman-key --lsign-key C0CD62BDFA1D478E12A9AE41EFC45376F3331ABD
```

Add to `/etc/pacman.conf`:

```ini
[git-weld]
Server = https://giripriyadarshan.github.io/arch-repo/$arch
```

Then sync and install:

```sh
sudo pacman -Syu git-weld
```

To build from the published `PKGBUILD` with `makepkg` instead:

```sh
git clone https://github.com/giripriyadarshan/arch-repo.git
cd arch-repo/pkgbuilds/git-weld-bin
makepkg -si
```

### Direct Package Download Fallback

Verify the download against `SHA256SUMS`, then install with your system package manager:

```sh
# Debian / Ubuntu:
sha256sum --ignore-missing -c SHA256SUMS
sudo dpkg -i git-weld_<version>_<arch>.deb

# Fedora / RHEL / openSUSE:
sha256sum --ignore-missing -c SHA256SUMS
sudo rpm -Uvh git-weld-<version>-1.<arch>.rpm

# Arch Linux:
sha256sum --ignore-missing -c SHA256SUMS
sudo pacman -U git-weld-<version>-1-<arch>.pkg.tar.zst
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
| `x86_64-unknown-linux-gnu` | `.tgz` | `.deb`, `.rpm`, `.pkg.tar.zst` |
| `x86_64-unknown-linux-musl` | `.tgz` | |
| `aarch64-unknown-linux-gnu` | `.tgz` | `.deb`, `.rpm`, `.pkg.tar.zst` |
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

## Option 9: GitHub Actions Setup (`actions/setup`)

In GitHub Actions workflows, install `git-weld` with the composite setup action (pass an explicit `version` while only prereleases exist, or when pinning a commit SHA or floating tag):

```yaml
- uses: giripriyadarshan/git-weld/actions/setup@v0.1.0
  with:
    verify-attestation: "true"
```

See [GitHub Actions](../guide/github-actions.md) for automated pull request conflict analysis workflows.

## Verify Your Installation

Ensure Cargo's binary directory (typically `~/.cargo/bin`) or your custom install location is on `PATH`, then run:

```sh
git-weld --version
git-weld --help
```

Next, follow the [Quickstart](quickstart.md) to register `git-weld` in a repository and run your first semantic merge.
