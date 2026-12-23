# Installation

`git-weld` ships as a single native binary with bundled `tree-sitter` grammars and a bundled SQLite engine. You can install a prebuilt release archive, verify and unpack a download manually, or build from source.

## Option 1: Prebuilt Binary via `cargo-binstall`

If you have [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall) installed:

```sh
cargo binstall git-weld
```

To install a pre-release build directly from the GitHub repository before it is promoted on crates.io:

```sh
cargo binstall --git https://github.com/giripriyadarshan/git-weld git-weld
```

`crates/git-weld/Cargo.toml` defines `[package.metadata.binstall]` pointing at GitHub Release archives, so `cargo-binstall` downloads the matching platform archive without compiling Rust or C dependencies.

## Option 2: Direct Download from GitHub Releases

Every `v*` tag triggers `.github/workflows/release.yml` to build, verify, and publish release archives plus SHA-256 checksums for these 8 targets:

| Target | Archive Format |
|--------|----------------|
| `x86_64-unknown-linux-gnu` | `.tgz` |
| `x86_64-unknown-linux-musl` | `.tgz` |
| `aarch64-unknown-linux-gnu` | `.tgz` |
| `aarch64-unknown-linux-musl` | `.tgz` |
| `aarch64-apple-darwin` | `.tgz` |
| `x86_64-apple-darwin` | `.tgz` |
| `x86_64-pc-windows-msvc` | `.zip` |
| `aarch64-pc-windows-msvc` | `.zip` |

Download the archive matching your platform alongside `SHA256SUMS` from the [GitHub Releases page](https://github.com/giripriyadarshan/git-weld/releases), verify the checksum, and place the binary on your `PATH`.

On Linux:

```sh
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf git-weld-x86_64-unknown-linux-gnu-v<version>.tgz
install -m 0755 git-weld-x86_64-unknown-linux-gnu-v<version>/git-weld ~/.local/bin/git-weld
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

## Option 3: Build from Source

### Prerequisites

- **Rust 1.90 or newer** (Rust Edition 2024, required by `tree-sitter`).
- **A C compiler** (such as `gcc` or `clang`, or MSVC Build Tools on Windows), because the bundled `tree-sitter` grammars, `rusqlite`, and `aws-lc` TLS library compile C code.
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
