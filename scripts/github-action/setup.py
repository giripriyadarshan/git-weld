#!/usr/bin/env python3
"""Cross-platform installer helper shared by actions/setup and the root action."""

from __future__ import annotations

import os
import pathlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile

FULL_SEMVER_TAG_RE = re.compile(
    r"^v[0-9]+\.[0-9]+\.[0-9]+(?:[+-][A-Za-z0-9._-]+)?$"
)


def parse_bool(value: str | None, name: str) -> bool:
    normalized = (value or "").strip().lower()
    if normalized in ("", "0", "false", "no", "off"):
        return False
    if normalized in ("1", "true", "yes", "on"):
        return True
    raise ValueError(f"invalid boolean value for {name}: {value!r}")


def resolve_version(explicit_version: str | None, action_ref: str | None) -> str:
    """Resolve release version without treating floating major tags or SHAs as tags."""
    explicit = (explicit_version or "").strip()
    if explicit:
        return explicit
    ref = (action_ref or "").strip()
    if FULL_SEMVER_TAG_RE.match(ref):
        return ref
    return "latest"


def binary_filename() -> str:
    return "git-weld.exe" if os.name == "nt" else "git-weld"


def write_github_output(outputs: dict[str, str]) -> None:
    output_file = os.environ.get("GITHUB_OUTPUT", "").strip()
    if not output_file:
        return
    with open(output_file, "a", encoding="utf-8") as handle:
        for key, value in outputs.items():
            delimiter = "GIT_WELD_EOF"
            while delimiter in value:
                delimiter += "_"
            handle.write(f"{key}<<{delimiter}\n{value}\n{delimiter}\n")


def append_github_path(directory: pathlib.Path) -> None:
    path_file = os.environ.get("GITHUB_PATH", "").strip()
    if not path_file:
        return
    with open(path_file, "a", encoding="utf-8") as handle:
        handle.write(f"{directory}\n")


def stage_local_binary(binary_path: pathlib.Path, dest_bin: pathlib.Path) -> None:
    if not binary_path.is_file():
        raise FileNotFoundError(f"binary-path does not exist or is not a file: {binary_path}")
    if binary_path.resolve() == dest_bin.resolve():
        return
    staged = dest_bin.with_name(f".{dest_bin.name}.tmp.{os.getpid()}")
    shutil.copy2(binary_path, staged)
    if os.name != "nt":
        mode = staged.stat().st_mode
        staged.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    os.replace(staged, dest_bin)


def run_release_installer(
    action_root: pathlib.Path,
    version: str,
    install_dir: pathlib.Path,
    repository: str,
    target: str,
    verify_attestation: bool,
    token: str = "",
) -> None:
    env = os.environ.copy()
    env["GIT_WELD_REPO"] = repository
    env["GIT_WELD_VERIFY_ATTESTATION"] = "1" if verify_attestation else "0"
    if verify_attestation and token and not (env.get("GH_TOKEN") or "").strip():
        env["GH_TOKEN"] = token

    if os.name == "nt":
        shell_bin = shutil.which("pwsh") or shutil.which("powershell")
        if not shell_bin:
            raise RuntimeError("neither pwsh nor powershell found on PATH")
        script = action_root / "scripts" / "install.ps1"
        cmd = [
            shell_bin,
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(script),
            "-Version",
            version,
            "-InstallDir",
            str(install_dir),
            "-Repo",
            repository,
        ]
        if target:
            cmd.extend(["-Target", target])
        if verify_attestation:
            cmd.append("-VerifyAttestation")
    else:
        script = action_root / "scripts" / "install.sh"
        cmd = [
            "sh",
            str(script),
            "--version",
            version,
            "--install-dir",
            str(install_dir),
        ]
        if target:
            cmd.extend(["--target", target])
        if verify_attestation:
            cmd.append("--verify-attestation")

    result = subprocess.run(cmd, env=env, check=False)
    if result.returncode != 0:
        if version == "latest":
            print(
                "git-weld setup: failed to resolve the latest stable release. "
                "If only prereleases exist (for example v0.1.0-rc.6), pass an explicit "
                "`version` input.",
                file=sys.stderr,
            )
        raise RuntimeError(f"git-weld installer exited with code {result.returncode}")


def main() -> int:
    default_action_root = pathlib.Path(__file__).resolve().parents[2]
    action_root = pathlib.Path(os.environ.get("ACTION_ROOT") or default_action_root).resolve()

    raw_install_dir = os.environ.get("INPUT_INSTALL_DIR", "").strip()
    if not raw_install_dir:
        runner_temp = os.environ.get("RUNNER_TEMP", "").strip() or tempfile.gettempdir()
        raw_install_dir = str(pathlib.Path(runner_temp) / "git-weld-bin")
    install_dir = pathlib.Path(raw_install_dir).expanduser().resolve()
    install_dir.mkdir(parents=True, exist_ok=True)

    repository = os.environ.get("INPUT_REPOSITORY", "").strip() or "giripriyadarshan/git-weld"
    target = os.environ.get("INPUT_TARGET", "").strip()
    verify_attestation = parse_bool(
        os.environ.get("INPUT_VERIFY_ATTESTATION"), "verify-attestation"
    )
    binary_path_raw = os.environ.get("INPUT_BINARY_PATH", "").strip()
    token = os.environ.get("INPUT_TOKEN", "").strip()
    resolved_version = resolve_version(
        os.environ.get("INPUT_VERSION"),
        os.environ.get("GITHUB_ACTION_REF"),
    )

    dest_bin = install_dir / binary_filename()
    if binary_path_raw:
        stage_local_binary(pathlib.Path(binary_path_raw).expanduser(), dest_bin)
    else:
        run_release_installer(
            action_root=action_root,
            version=resolved_version,
            install_dir=install_dir,
            repository=repository,
            target=target,
            verify_attestation=verify_attestation,
            token=token,
        )

    if not dest_bin.is_file():
        raise RuntimeError(f"expected installed binary at {dest_bin}")

    probe = subprocess.run(
        [str(dest_bin), "--version"],
        capture_output=True,
        text=True,
        check=True,
    )
    version_output = (probe.stdout or probe.stderr).strip()
    parsed_version = version_output.split()[-1] if version_output else resolved_version

    append_github_path(install_dir)
    write_github_output({"version": parsed_version, "binary": str(dest_bin)})
    print(f"Configured {version_output} at {dest_bin}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:  # noqa: BLE001
        print(f"git-weld setup error: {exc}", file=sys.stderr)
        raise SystemExit(1)
