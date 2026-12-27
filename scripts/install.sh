#!/bin/sh
set -eu

REPO="${GIT_WELD_REPO:-giripriyadarshan/git-weld}"
VERSION="${GIT_WELD_VERSION:-}"
INSTALL_DIR="${GIT_WELD_INSTALL_DIR:-${HOME}/.local/bin}"
TARGET="${GIT_WELD_TARGET:-}"
VERIFY_ATTESTATION="${GIT_WELD_VERIFY_ATTESTATION:-0}"
TMPDIR_WORK=""

usage() {
  cat <<'EOF'
Install git-weld from GitHub Releases with SHA-256 verification.

Usage:
  install.sh [--version <version>] [--install-dir <dir>] [--target <triple>] [--verify-attestation]

Environment variables:
  GIT_WELD_VERSION             Release version or tag to install (for example: 0.1.0 or v0.1.0)
  GIT_WELD_INSTALL_DIR         Destination directory (default: $HOME/.local/bin)
  GIT_WELD_TARGET              Override target triple (for example: x86_64-unknown-linux-gnu)
  GIT_WELD_REPO                GitHub repository in owner/name format (default: giripriyadarshan/git-weld)
  GIT_WELD_VERIFY_ATTESTATION  Verify SLSA build provenance with gh (1/true/yes/on)
EOF
}

err() {
  printf 'install.sh: error: %s\n' "$1" >&2
  exit 1
}

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    err "required command not found: $1"
  fi
}

cleanup() {
  if [ -n "${TMPDIR_WORK}" ] && [ -d "${TMPDIR_WORK}" ]; then
    rm -rf "${TMPDIR_WORK}"
  fi
}

validate_token() {
  label="$1"
  value="$2"
  case "${value}" in
    ""|*/*|*..*|*[!A-Za-z0-9._+-]*)
      err "invalid ${label}: ${value}"
      ;;
  esac
}

parse_bool() {
  lower="$(printf '%s' "$1" | tr 'A-Z' 'a-z')"
  case "${lower}" in
    ""|0|false|no|off)
      printf '0\n'
      ;;
    1|true|yes|on)
      printf '1\n'
      ;;
    *)
      err "invalid boolean value for GIT_WELD_VERIFY_ATTESTATION: $1"
      ;;
  esac
}

validate_repo() {
  case "$1" in
    */*/*|/*|*/|*..*|""|*[!A-Za-z0-9._/-]*)
      err "invalid repository: $1"
      ;;
    */*)
      ;;
    *)
      err "invalid repository (expected owner/name): $1"
      ;;
  esac
}

download() {
  url="$1"
  dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -fsSL "${url}" -o "${dest}"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "${dest}" "${url}"
  else
    err "either curl or wget is required to download release assets"
  fi
}

resolve_latest_tag() {
  latest_url="https://github.com/${REPO}/releases/latest"
  resolved_url=""
  if command -v curl >/dev/null 2>&1; then
    resolved_url="$(curl --proto '=https' --tlsv1.2 -fsSL -o /dev/null -w '%{url_effective}' "${latest_url}")"
  elif command -v wget >/dev/null 2>&1; then
    api_url="https://api.github.com/repos/${REPO}/releases/latest"
    tag="$(wget -qO- "${api_url}" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    if [ -n "${tag}" ]; then
      printf '%s\n' "${tag}"
      return 0
    fi
    err "failed to resolve latest release tag from ${api_url}"
  else
    err "either curl or wget is required to resolve the latest release"
  fi

  case "${resolved_url}" in
    https://github.com/*/releases/tag/*)
      tag="${resolved_url##*/releases/tag/}"
      tag="${tag%%[?#]*}"
      printf '%s\n' "${tag}"
      ;;
    *)
      err "could not determine latest release tag from ${resolved_url}"
      ;;
  esac
}

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"

  case "${os}" in
    Linux)
      case "${arch}" in
        x86_64|amd64)
          printf '%s\n' "x86_64-unknown-linux-musl"
          ;;
        aarch64|arm64)
          printf '%s\n' "aarch64-unknown-linux-musl"
          ;;
        *)
          err "unsupported Linux architecture: ${arch}"
          ;;
      esac
      ;;
    Darwin)
      case "${arch}" in
        arm64|aarch64)
          printf '%s\n' "aarch64-apple-darwin"
          ;;
        x86_64)
          printf '%s\n' "x86_64-apple-darwin"
          ;;
        *)
          err "unsupported macOS architecture: ${arch}"
          ;;
      esac
      ;;
    *)
      err "unsupported operating system: ${os} (use scripts/install.ps1 on Windows)"
      ;;
  esac
}

compute_sha256() {
  file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "${file}" | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "${file}" | awk '{ print $1 }'
  else
    err "either sha256sum or shasum is required to verify checksums"
  fi
}

lookup_expected_sha256() {
  sums_file="$1"
  archive_name="$2"
  awk -v name="${archive_name}" '
    BEGIN {
      found = 0
    }
    NF >= 2 {
      sub(/\r$/, "")
      file = $2
      sub(/^\*/, "", file)
      sub(/^\.\//, "", file)
      if (file == name) {
        print tolower($1)
        found++
      }
    }
    END {
      if (found != 1) {
        exit 1
      }
    }
  ' "${sums_file}"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      [ "$#" -ge 2 ] || err "--version requires a value"
      VERSION="$2"
      shift 2
      ;;
    --install-dir)
      [ "$#" -ge 2 ] || err "--install-dir requires a value"
      INSTALL_DIR="$2"
      shift 2
      ;;
    --target)
      [ "$#" -ge 2 ] || err "--target requires a value"
      TARGET="$2"
      shift 2
      ;;
    --verify-attestation)
      VERIFY_ATTESTATION="1"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      err "unknown option: $1 (run with --help for usage)"
      ;;
  esac
done

validate_repo "${REPO}"
VERIFY_ATTESTATION="$(parse_bool "${VERIFY_ATTESTATION}")"
need_cmd uname
need_cmd tar
need_cmd mktemp
need_cmd awk
need_cmd cp
need_cmd chmod
need_cmd mv
need_cmd mkdir
need_cmd sed
need_cmd head
need_cmd tr

if [ -z "${INSTALL_DIR}" ]; then
  err "install directory must not be empty"
fi

if [ -z "${TARGET}" ]; then
  TARGET="$(detect_target)"
else
  validate_token "target" "${TARGET}"
fi

if [ -z "${VERSION}" ] || [ "${VERSION}" = "latest" ]; then
  TAG="$(resolve_latest_tag)"
else
  case "${VERSION}" in
    v*)
      TAG="${VERSION}"
      ;;
    *)
      TAG="v${VERSION}"
      ;;
  esac
fi

validate_token "release tag" "${TAG}"
case "${TAG}" in
  v[0-9]*)
    ;;
  *)
    err "release tag must start with v<digit>: ${TAG}"
    ;;
esac

PKG_DIR="git-weld-${TARGET}-${TAG}"
ARCHIVE_NAME="${PKG_DIR}.tgz"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

TMPDIR_WORK="$(mktemp -d 2>/dev/null || mktemp -d -t git-weld-install)"
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

ARCHIVE_PATH="${TMPDIR_WORK}/${ARCHIVE_NAME}"
SUMS_PATH="${TMPDIR_WORK}/SHA256SUMS"

printf 'Downloading %s...\n' "${ARCHIVE_NAME}"
download "${BASE_URL}/${ARCHIVE_NAME}" "${ARCHIVE_PATH}"
download "${BASE_URL}/SHA256SUMS" "${SUMS_PATH}"

expected_sha="$(lookup_expected_sha256 "${SUMS_PATH}" "${ARCHIVE_NAME}")" \
  || err "missing or ambiguous SHA256SUMS entry for ${ARCHIVE_NAME}"

case "${expected_sha}" in
  *[!0-9a-f]*)
    err "invalid SHA-256 digest in SHA256SUMS for ${ARCHIVE_NAME}"
    ;;
esac
if [ "${#expected_sha}" -ne 64 ]; then
  err "unexpected SHA-256 digest length in SHA256SUMS for ${ARCHIVE_NAME}"
fi

actual_sha="$(compute_sha256 "${ARCHIVE_PATH}" | tr 'A-F' 'a-f')"
if [ "${actual_sha}" != "${expected_sha}" ]; then
  err "SHA-256 verification failed for ${ARCHIVE_NAME}: expected ${expected_sha}, got ${actual_sha}"
fi

if [ "${VERIFY_ATTESTATION}" = "1" ]; then
  need_cmd gh
  printf 'Verifying SLSA build provenance for %s...\n' "${ARCHIVE_NAME}"
  gh attestation verify "${ARCHIVE_PATH}" --repo "${REPO}"
fi

tar -xzf "${ARCHIVE_PATH}" -C "${TMPDIR_WORK}"

SOURCE_BIN="${TMPDIR_WORK}/${PKG_DIR}/git-weld"
if [ ! -f "${SOURCE_BIN}" ]; then
  err "expected binary not found inside archive: ${PKG_DIR}/git-weld"
fi

mkdir -p "${INSTALL_DIR}"
DEST_BIN="${INSTALL_DIR}/git-weld"
STAGED_BIN="${INSTALL_DIR}/.git-weld.tmp.$$"
cp "${SOURCE_BIN}" "${STAGED_BIN}"
chmod 0755 "${STAGED_BIN}"
mv -f "${STAGED_BIN}" "${DEST_BIN}"

printf 'Installed git-weld %s to %s\n' "${TAG}" "${DEST_BIN}"

install_dir_check="${INSTALL_DIR}"
if [ "${install_dir_check}" != "/" ]; then
  install_dir_check="${install_dir_check%/}"
fi
case ":${PATH:-}:" in
  *:"${install_dir_check}":*)
    ;;
  *)
    printf 'Note: %s is not on PATH. Add it to your shell profile to run git-weld directly.\n' "${INSTALL_DIR}"
    ;;
esac
