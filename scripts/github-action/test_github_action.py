#!/usr/bin/env python3
"""Offline integration and unit tests for git-weld GitHub Actions scripts."""

from __future__ import annotations

import functools
import http.server
import importlib.util
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse
from typing import Any
from unittest import mock

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
SCRIPT_DIR = REPO_ROOT / "scripts" / "github-action"


def load_module(name: str, path: pathlib.Path) -> Any:
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    import sys

    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


setup_mod = load_module("git_weld_setup", SCRIPT_DIR / "setup.py")
analyze_mod = load_module("git_weld_analyze", SCRIPT_DIR / "analyze_pr_conflicts.py")


def find_test_binary() -> pathlib.Path:
    raw = os.environ.get("GIT_WELD_TEST_BIN", "").strip()
    if raw:
        candidate = pathlib.Path(raw).resolve()
        if candidate.is_file():
            return candidate
    exe = "git-weld.exe" if os.name == "nt" else "git-weld"
    default = REPO_ROOT / "target" / "debug" / exe
    if default.is_file():
        return default
    raise unittest.SkipTest(
        f"git-weld binary not found (set GIT_WELD_TEST_BIN or build {default})"
    )


def git_run(cwd: pathlib.Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    env = os.environ.copy()
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    env["GIT_CONFIG_GLOBAL"] = str(cwd / ".no-global-gitconfig")
    env["GIT_TERMINAL_PROMPT"] = "0"
    return subprocess.run(
        ["git", *args],
        cwd=str(cwd),
        env=env,
        text=True,
        capture_output=True,
        check=check,
    )


def parse_outputs(path: pathlib.Path) -> dict[str, str]:
    outputs: dict[str, str] = {}
    if not path.is_file():
        return outputs
    lines = path.read_text(encoding="utf-8").splitlines()
    idx = 0
    while idx < len(lines):
        line = lines[idx]
        if "<<" in line:
            key, delim = line.split("<<", 1)
            idx += 1
            buf: list[str] = []
            while idx < len(lines) and lines[idx] != delim:
                buf.append(lines[idx])
                idx += 1
            outputs[key] = "\n".join(buf)
        idx += 1
    return outputs


class MockGitHubState:
    def __init__(self, repo: str = "acme/widget") -> None:
        self.repo = repo
        self.pulls: dict[int, dict[str, Any]] = {}
        self.comments: dict[int, list[dict[str, Any]]] = {}
        self.next_comment_id = 1
        self.next_pr_number = 100
        self.forbid_create_pull = False
        self.requests: list[tuple[str, str]] = []
        self.lock = threading.Lock()

    def add_pr(
        self,
        number: int,
        head_ref: str,
        base_ref: str = "main",
        *,
        draft: bool = False,
        fork: bool = False,
        labels: list[str] | None = None,
        state: str = "open",
    ) -> None:
        self.pulls[number] = {
            "number": number,
            "state": state,
            "draft": draft,
            "title": f"PR {number}",
            "html_url": f"https://github.com/{self.repo}/pull/{number}",
            "head": {
                "ref": head_ref,
                "repo": {"full_name": "other/fork" if fork else self.repo},
            },
            "base": {
                "ref": base_ref,
                "repo": {"full_name": self.repo},
            },
            "labels": [{"name": name} for name in (labels or [])],
        }
        self.comments.setdefault(number, [])


class MockGitHubHandler(http.server.BaseHTTPRequestHandler):
    state: MockGitHubState

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return

    def _send_json(self, status: int, payload: Any) -> None:
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _read_json(self) -> dict[str, Any]:
        length = int(self.headers.get("Content-Length", "0"))
        if length <= 0:
            return {}
        return json.loads(self.rfile.read(length).decode("utf-8"))

    def do_GET(self) -> None:  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        query = urllib.parse.parse_qs(parsed.query)
        prefix = f"/repos/{self.state.repo}"
        with self.state.lock:
            self.state.requests.append(("GET", parsed.path))
            if parsed.path == f"{prefix}/pulls":
                items = list(self.state.pulls.values())
                if "state" in query:
                    items = [p for p in items if p["state"] == query["state"][0]]
                if "base" in query:
                    items = [p for p in items if p["base"]["ref"] == query["base"][0]]
                if "head" in query:
                    head_filter = query["head"][0]
                    branch = head_filter.split(":", 1)[-1]
                    items = [p for p in items if p["head"]["ref"] == branch]
                self._send_json(200, items)
                return
            if parsed.path.startswith(f"{prefix}/pulls/"):
                pr_num = int(parsed.path.rsplit("/", 1)[-1])
                pr = self.state.pulls.get(pr_num)
                if not pr:
                    self._send_json(404, {"message": "not found"})
                    return
                self._send_json(200, pr)
                return
            if parsed.path.startswith(f"{prefix}/issues/") and parsed.path.endswith("/comments"):
                pr_num = int(parsed.path.split("/")[-2])
                self._send_json(200, self.state.comments.get(pr_num, []))
                return
        self._send_json(404, {"message": f"unhandled GET {parsed.path}"})

    def do_POST(self) -> None:  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        payload = self._read_json()
        prefix = f"/repos/{self.state.repo}"
        with self.state.lock:
            self.state.requests.append(("POST", parsed.path))
            if parsed.path.startswith(f"{prefix}/issues/") and parsed.path.endswith("/comments"):
                pr_num = int(parsed.path.split("/")[-2])
                comment = {
                    "id": self.state.next_comment_id,
                    "body": payload.get("body", ""),
                }
                self.state.next_comment_id += 1
                self.state.comments.setdefault(pr_num, []).append(comment)
                self._send_json(201, comment)
                return
            if parsed.path == f"{prefix}/pulls":
                if self.state.forbid_create_pull:
                    self._send_json(
                        403,
                        {"message": "GitHub Actions is not permitted to create or approve pull requests."},
                    )
                    return
                pr_num = self.state.next_pr_number
                self.state.next_pr_number += 1
                pr = {
                    "number": pr_num,
                    "state": "open",
                    "draft": False,
                    "title": payload.get("title", ""),
                    "body": payload.get("body", ""),
                    "html_url": f"https://github.com/{self.state.repo}/pull/{pr_num}",
                    "head": {"ref": payload["head"], "repo": {"full_name": self.state.repo}},
                    "base": {"ref": payload["base"], "repo": {"full_name": self.state.repo}},
                    "labels": [],
                }
                self.state.pulls[pr_num] = pr
                self.state.comments.setdefault(pr_num, [])
                self._send_json(201, pr)
                return
        self._send_json(404, {"message": f"unhandled POST {parsed.path}"})

    def do_PATCH(self) -> None:  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        payload = self._read_json()
        prefix = f"/repos/{self.state.repo}"
        with self.state.lock:
            self.state.requests.append(("PATCH", parsed.path))
            if parsed.path.startswith(f"{prefix}/issues/comments/"):
                comment_id = int(parsed.path.rsplit("/", 1)[-1])
                for comments in self.state.comments.values():
                    for comment in comments:
                        if int(comment["id"]) == comment_id:
                            comment["body"] = payload.get("body", "")
                            self._send_json(200, comment)
                            return
                self._send_json(404, {"message": "comment not found"})
                return
            if parsed.path.startswith(f"{prefix}/pulls/"):
                pr_num = int(parsed.path.rsplit("/", 1)[-1])
                pr = self.state.pulls.get(pr_num)
                if not pr:
                    self._send_json(404, {"message": "pr not found"})
                    return
                pr["body"] = payload.get("body", "")
                self._send_json(200, pr)
                return
        self._send_json(404, {"message": f"unhandled PATCH {parsed.path}"})


class SetupUnitTests(unittest.TestCase):
    def test_resolve_version_requires_full_semver_tag(self) -> None:
        self.assertEqual(setup_mod.resolve_version("0.2.0", "main"), "0.2.0")
        self.assertEqual(setup_mod.resolve_version("", "v0.1.0"), "v0.1.0")
        self.assertEqual(setup_mod.resolve_version("", "v0.1.0-rc.6"), "v0.1.0-rc.6")
        # Floating major tags, branches, and commit SHAs must fall back to latest.
        self.assertEqual(setup_mod.resolve_version("", "v1"), "latest")
        self.assertEqual(setup_mod.resolve_version("", "v0"), "latest")
        self.assertEqual(setup_mod.resolve_version("", "main"), "latest")
        self.assertEqual(
            setup_mod.resolve_version("", "8b65cca000000000000000000000000000000000"),
            "latest",
        )

    def test_stage_local_binary_writes_outputs_and_path(self) -> None:
        binary = find_test_binary()
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            install_dir = root / "bin"
            gh_path = root / "github_path"
            gh_out = root / "github_output"
            env = os.environ.copy()
            env.update(
                {
                    "INPUT_BINARY_PATH": str(binary),
                    "INPUT_INSTALL_DIR": str(install_dir),
                    "GITHUB_PATH": str(gh_path),
                    "GITHUB_OUTPUT": str(gh_out),
                }
            )
            res = subprocess.run(
                [sys.executable, str(SCRIPT_DIR / "setup.py")],
                env=env,
                text=True,
                capture_output=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertIn(str(install_dir.resolve()), gh_path.read_text(encoding="utf-8"))
            outputs = parse_outputs(gh_out)
            self.assertTrue(pathlib.Path(outputs["binary"]).is_file())
            self.assertTrue(outputs["version"])

    def test_run_release_installer_sets_gh_token_only_when_verifying_attestation(self) -> None:
        captured_envs: list[dict[str, str]] = []

        def fake_run(cmd: list[str], env: dict[str, str], check: bool = False) -> Any:
            captured_envs.append(dict(env))
            return mock.Mock(returncode=0)

        with tempfile.TemporaryDirectory() as tmp:
            install_dir = pathlib.Path(tmp) / "bin"
            base_env = {k: v for k, v in os.environ.items() if k != "GH_TOKEN"}
            with (
                mock.patch.dict(os.environ, base_env, clear=True),
                mock.patch.object(setup_mod.subprocess, "run", side_effect=fake_run),
            ):
                setup_mod.run_release_installer(
                    action_root=REPO_ROOT,
                    version="v0.1.0-rc.6",
                    install_dir=install_dir,
                    repository="giripriyadarshan/git-weld",
                    target="",
                    verify_attestation=False,
                    token="ghs_test_token",
                )
                setup_mod.run_release_installer(
                    action_root=REPO_ROOT,
                    version="v0.1.0-rc.6",
                    install_dir=install_dir,
                    repository="giripriyadarshan/git-weld",
                    target="",
                    verify_attestation=True,
                    token="ghs_test_token",
                )

            preset_env = dict(base_env)
            preset_env["GH_TOKEN"] = "existing_token"
            with (
                mock.patch.dict(os.environ, preset_env, clear=True),
                mock.patch.object(setup_mod.subprocess, "run", side_effect=fake_run),
            ):
                setup_mod.run_release_installer(
                    action_root=REPO_ROOT,
                    version="v0.1.0-rc.6",
                    install_dir=install_dir,
                    repository="giripriyadarshan/git-weld",
                    target="",
                    verify_attestation=True,
                    token="ghs_test_token",
                )

        self.assertNotIn("GH_TOKEN", captured_envs[0])
        self.assertEqual(captured_envs[1].get("GH_TOKEN"), "ghs_test_token")
        self.assertEqual(captured_envs[2].get("GH_TOKEN"), "existing_token")

    def test_marketplace_action_metadata_invariants(self) -> None:
        root_action = (REPO_ROOT / "action.yml").read_text(encoding="utf-8")
        setup_action = (REPO_ROOT / "actions" / "setup" / "action.yml").read_text(
            encoding="utf-8"
        )

        def top_level_field(text: str, field: str) -> str:
            match = re.search(rf"^{re.escape(field)}:\s*(.+)$", text, re.MULTILINE)
            self.assertIsNotNone(match, f"missing top-level {field}: in action.yml")
            assert match is not None
            return match.group(1).strip().strip("'\"")

        name = top_level_field(root_action, "name")
        author = top_level_field(root_action, "author")
        description = top_level_field(root_action, "description")
        self.assertTrue(name)
        self.assertTrue(author)
        self.assertGreaterEqual(len(description), 1)
        self.assertLessEqual(
            len(description),
            125,
            f"Marketplace description exceeds 125 chars ({len(description)}): {description}",
        )

        branding_match = re.search(
            r"^branding:\s*\n((?:[ \t]+.+\n?)+)", root_action, re.MULTILINE
        )
        self.assertIsNotNone(branding_match, "missing branding: block in root action.yml")
        assert branding_match is not None
        branding_block = branding_match.group(1)
        icon_match = re.search(r"^\s+icon:\s*(\S+)\s*$", branding_block, re.MULTILINE)
        color_match = re.search(r"^\s+color:\s*(\S+)\s*$", branding_block, re.MULTILINE)
        self.assertIsNotNone(icon_match, "missing branding.icon in root action.yml")
        self.assertIsNotNone(color_match, "missing branding.color in root action.yml")
        assert icon_match is not None and color_match is not None
        self.assertEqual(icon_match.group(1).strip("'\""), "git-merge")
        allowed_colors = {
            "white",
            "black",
            "yellow",
            "blue",
            "green",
            "orange",
            "red",
            "purple",
            "gray-dark",
        }
        self.assertIn(color_match.group(1).strip("'\""), allowed_colors)

        self.assertIn("INPUT_TOKEN: ${{ inputs.token }}", root_action)
        self.assertIn("INPUT_TOKEN: ${{ inputs.token }}", setup_action)
        self.assertRegex(setup_action, re.compile(r"^  token:\s*$", re.MULTILINE))


class ActionIntegrationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.binary = find_test_binary()
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.origin = self.root / "origin.git"
        self.work = self.root / "work"
        self.runner_temp = self.root / "runner-temp"
        self.install_dir = self.root / "install-bin"
        self.runner_temp.mkdir()
        self.install_dir.mkdir()
        shutil.copy2(self.binary, self.install_dir / ("git-weld.exe" if os.name == "nt" else "git-weld"))
        if os.name != "nt":
            (self.install_dir / "git-weld").chmod(0o755)

        git_run(self.root, "init", "--bare", "--initial-branch=main", str(self.origin))
        git_run(self.root, "clone", str(self.origin), str(self.work))
        git_run(self.work, "config", "user.name", "Tester")
        git_run(self.work, "config", "user.email", "tester@example.invalid")
        git_run(self.work, "config", "commit.gpgsign", "false")
        git_run(self.work, "config", "core.autocrlf", "false")

        # Tracked .gitattributes marks generated/*.rs as binary so core.attributesFile must NOT override it.
        (self.work / ".gitattributes").write_text("generated/*.rs binary\n", encoding="utf-8")
        (self.work / "generated").mkdir()
        (self.work / "generated" / "gen.rs").write_text("fn gen() -> u32 { 1 }\n", encoding="utf-8")
        (self.work / "src").mkdir()
        (self.work / "src" / "lib.rs").write_text("fn alpha() -> u32 {\n    1\n}\n", encoding="utf-8")
        (self.work / "src" / "clean.rs").write_text("fn clean() -> u32 {\n    1\n}\n", encoding="utf-8")
        (self.work / "Cargo.lock").write_text("version = 1\n", encoding="utf-8")
        git_run(self.work, "add", ".")
        git_run(self.work, "commit", "-m", "base")
        git_run(self.work, "push", "-u", "origin", "main")

        def make_pr_branch(branch: str, edits: dict[str, str], pr_num: int) -> None:
            git_run(self.work, "checkout", "-B", branch, "main")
            for rel, content in edits.items():
                path = self.work / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
            git_run(self.work, "add", ".")
            git_run(self.work, "commit", "-m", f"update {branch}")
            git_run(self.work, "push", "--force", "origin", f"HEAD:refs/heads/{branch}")
            git_run(self.work, "push", "--force", "origin", f"HEAD:refs/pull/{pr_num}/head")

        # PR 1: clean
        make_pr_branch("feat/clean", {"src/clean.rs": "fn clean() -> u32 {\n    2\n}\n"}, 1)
        # PR 2: resolvable .rs conflict
        make_pr_branch("feat/resolvable", {"src/lib.rs": "fn alpha() -> u32 {\n    2\n}\n"}, 2)
        # PR 3: partial (.rs + Cargo.lock)
        make_pr_branch(
            "feat/partial",
            {
                "src/lib.rs": "fn alpha() -> u32 {\n    2\n}\n",
                "Cargo.lock": "version = 2\n",
            },
            3,
        )
        # PR 4: unsupported file only (Cargo.lock)
        make_pr_branch("feat/lockonly", {"Cargo.lock": "version = 2\n"}, 4)
        # PR 5: generated/*.rs marked binary in tracked .gitattributes
        make_pr_branch(
            "feat/generated",
            {"generated/gen.rs": "fn gen() -> u32 { 2 }\n"},
            5,
        )
        # PR 6: draft (same conflict as PR 2)
        make_pr_branch("feat/draft", {"src/lib.rs": "fn alpha() -> u32 {\n    4\n}\n"}, 6)
        # PR 7: fork (same conflict as PR 2)
        make_pr_branch("feat/fork", {"src/lib.rs": "fn alpha() -> u32 {\n    5\n}\n"}, 7)

        # Advance main so PRs 2..7 conflict.
        git_run(self.work, "checkout", "main")
        (self.work / "src" / "lib.rs").write_text("fn alpha() -> u32 {\n    3\n}\n", encoding="utf-8")
        (self.work / "Cargo.lock").write_text("version = 3\n", encoding="utf-8")
        (self.work / "generated" / "gen.rs").write_text("fn gen() -> u32 { 3 }\n", encoding="utf-8")
        git_run(self.work, "add", ".")
        git_run(self.work, "commit", "-m", "advance main")
        git_run(self.work, "push", "origin", "main")

        self.gh_state = MockGitHubState()
        self.gh_state.add_pr(1, "feat/clean")
        self.gh_state.add_pr(2, "feat/resolvable", labels=["auto-weld"])
        self.gh_state.add_pr(3, "feat/partial", labels=["auto-weld"])
        self.gh_state.add_pr(4, "feat/lockonly", labels=["auto-weld"])
        self.gh_state.add_pr(5, "feat/generated")
        self.gh_state.add_pr(6, "feat/draft", draft=True)
        self.gh_state.add_pr(7, "feat/fork", fork=True)

        handler = type("BoundHandler", (MockGitHubHandler,), {"state": self.gh_state})
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.api_url = f"http://127.0.0.1:{self.server.server_port}"
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.tmp.cleanup()

    def run_action(
        self,
        extra_env: dict[str, str],
        *,
        work_dir: pathlib.Path | None = None,
    ) -> tuple[subprocess.CompletedProcess[str], dict[str, str], pathlib.Path]:
        target_dir = work_dir or self.work
        gh_out = self.root / f"out-{len(self.gh_state.requests)}.txt"
        gh_summary = self.root / f"summary-{len(self.gh_state.requests)}.md"
        env = os.environ.copy()
        for key in list(env):
            if key.startswith(("WELD_", "INPUT_", "TYPESAFE_", "OLLAMA_", "GEMINI_", "CLOUDFLARE_", "OPENAI_")):
                env.pop(key, None)
        env.update(
            {
                "GIT_CONFIG_NOSYSTEM": "1",
                "GIT_CONFIG_GLOBAL": str(self.root / ".no-global-gitconfig"),
                "INSTALL_DIR": str(self.install_dir),
                "RUNNER_TEMP": str(self.runner_temp),
                "GITHUB_REPOSITORY": self.gh_state.repo,
                "GITHUB_API_URL": self.api_url,
                "GITHUB_REF_NAME": "main",
                "GITHUB_OUTPUT": str(gh_out),
                "GITHUB_STEP_SUMMARY": str(gh_summary),
                "INPUT_TOKEN": "test-token",
                "INPUT_PROVIDER": "mock",
                "INPUT_REPO_DIR": str(target_dir),
                "WELD_MOCK_DECISION": json.dumps(
                    {"decision": "TakeTheirs", "confidence": 0.99, "reason": "theirs wins"}
                ),
            }
        )
        env.update(extra_env)
        proc = subprocess.run(
            ["python3", str(SCRIPT_DIR / "analyze_pr_conflicts.py")],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        return proc, parse_outputs(gh_out), gh_summary

    def test_push_scan_filters_fingerprints_and_respects_gitattributes(self) -> None:
        proc, outputs, summary = self.run_action({"GITHUB_EVENT_NAME": "push"})
        self.assertEqual(proc.returncode, 0, proc.stderr)
        results = {row["pr"]: row for row in json.loads(outputs["results-json"])}

        self.assertEqual(results[1]["status"], "clean")
        self.assertEqual(results[2]["status"], "resolved")
        self.assertEqual(results[3]["status"], "partial")
        self.assertEqual(results[4]["status"], "skipped_unsupported")
        # generated/gen.rs is marked binary in tracked .gitattributes, so git-weld never decides it.
        self.assertEqual(results[5]["status"], "skipped_unsupported")
        self.assertNotIn(6, results)  # draft skipped
        self.assertNotIn(7, results)  # fork skipped

        # Sticky comments exist only for PR 2 and PR 3; PR 2 includes diff preview + .patch file.
        self.assertEqual(len(self.gh_state.comments[1]), 0)
        self.assertEqual(len(self.gh_state.comments[2]), 1)
        self.assertIn("Resolved diff preview", self.gh_state.comments[2][0]["body"])
        self.assertIn("<!-- git-weld-action fingerprint=", self.gh_state.comments[2][0]["body"])
        self.assertEqual(len(self.gh_state.comments[3]), 1)
        self.assertEqual(len(self.gh_state.comments[4]), 0)
        self.assertEqual(len(self.gh_state.comments[5]), 0)
        patch_path = pathlib.Path(outputs["patches-dir"]) / "pr-2.patch"
        self.assertTrue(patch_path.is_file())
        patch_text = patch_path.read_text(encoding="utf-8")
        self.assertIn("-    2", patch_text)
        self.assertIn("+    3", patch_text)
        self.assertIn(".\n\ngit-weld resolved all 1 chunk", self.gh_state.comments[2][0]["body"])
        self.assertTrue(summary.is_file())

        # No leftover detached worktrees or dirty checkout in self.work.
        wt_list = git_run(self.work, "worktree", "list").stdout.strip().splitlines()
        self.assertEqual(len(wt_list), 1)
        self.assertEqual(git_run(self.work, "status", "--porcelain").stdout.strip(), "")

        # Push an unrelated commit to main: fingerprint matches, so zero PATCH calls occur.
        (self.work / "README.txt").write_text("unrelated\n", encoding="utf-8")
        git_run(self.work, "add", "README.txt")
        git_run(self.work, "commit", "-m", "unrelated")
        git_run(self.work, "push", "origin", "main")
        before_patches = sum(1 for m, _ in self.gh_state.requests if m == "PATCH")
        proc2, outputs2, _ = self.run_action({"GITHUB_EVENT_NAME": "push"})
        self.assertEqual(proc2.returncode, 0, proc2.stderr)
        results2 = {row["pr"]: row for row in json.loads(outputs2["results-json"])}
        self.assertEqual(results2[2]["status"], "unchanged")
        self.assertEqual(results2[3]["status"], "unchanged")
        after_patches = sum(1 for m, _ in self.gh_state.requests if m == "PATCH")
        self.assertEqual(before_patches, after_patches)

        # Label filter and max-prs budget check.
        proc3, outputs3, _ = self.run_action(
            {
                "GITHUB_EVENT_NAME": "push",
                "INPUT_LABEL": "auto-weld",
                "INPUT_MAX_PRS": "1",
                "INPUT_PULL_REQUEST": "",
            }
        )
        self.assertEqual(proc3.returncode, 0, proc3.stderr)
        results3 = {row["pr"]: row for row in json.loads(outputs3["results-json"])}
        self.assertEqual(set(results3.keys()), {2, 3, 4})

        # Change conflicted file on main: fingerprint changes and existing comment is PATCHed in place.
        (self.work / "src" / "lib.rs").write_text("fn alpha() -> u32 {\n    99\n}\n", encoding="utf-8")
        git_run(self.work, "add", "src/lib.rs")
        git_run(self.work, "commit", "-m", "change conflict")
        git_run(self.work, "push", "origin", "main")
        proc4, outputs4, _ = self.run_action({"GITHUB_EVENT_NAME": "push", "INPUT_LABEL": "auto-weld"})
        self.assertEqual(proc4.returncode, 0, proc4.stderr)
        results4 = {row["pr"]: row for row in json.loads(outputs4["results-json"])}
        self.assertEqual(results4[2]["status"], "resolved")
        self.assertEqual(len(self.gh_state.comments[2]), 1)
        self.assertGreater(sum(1 for m, _ in self.gh_state.requests if m == "PATCH"), after_patches)

    def test_pr_mode_creates_updates_and_handles_403_fallback(self) -> None:
        # First run creates helper sub-PR for PR 2, does NOT push for partial PR 3 or fork PR 7.
        proc, outputs, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "push", "INPUT_MODE": "pr", "INPUT_ALLOW_FORKS": "true"}
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(outputs["helper-prs"], "1")
        remote_heads = git_run(self.work, "ls-remote", "--heads", "origin", "git-weld/pr-*").stdout
        self.assertIn("refs/heads/git-weld/pr-2", remote_heads)
        self.assertNotIn("git-weld/pr-3", remote_heads)
        self.assertNotIn("git-weld/pr-7", remote_heads)
        self.assertIn("#100", self.gh_state.comments[2][0]["body"])
        self.assertIn("fork", self.gh_state.comments[7][0]["body"].lower())

        # Re-run via explicit PR 2 updates existing helper PR #100 instead of creating a second one.
        proc2, outputs2, _ = self.run_action({"INPUT_MODE": "pr", "INPUT_PULL_REQUEST": "2"})
        self.assertEqual(proc2.returncode, 0, proc2.stderr)
        self.assertEqual(outputs2["helper-prs"], "1")
        self.assertNotIn(101, self.gh_state.pulls)

        # HTTP 403 on create_pull falls back cleanly to comment mode.
        self.gh_state.forbid_create_pull = True
        self.gh_state.add_pr(8, "feat/resolvable")
        git_run(
            self.work,
            "push",
            "--force",
            "origin",
            "refs/heads/feat/resolvable:refs/pull/8/head",
        )
        proc3, outputs3, _ = self.run_action({"INPUT_MODE": "pr", "INPUT_PULL_REQUEST": "8"})
        self.assertEqual(proc3.returncode, 0, proc3.stderr)
        self.assertEqual(outputs3["helper-prs"], "0")
        self.assertIn("403", self.gh_state.comments[8][0]["body"])

    def test_issue_comment_chatops_authorization_and_clean_confirmation(self) -> None:
        event_file = self.root / "event.json"

        def emit_event(is_pr: bool, body: str, association: str, pr_num: int = 1) -> None:
            issue: dict[str, Any] = {"number": pr_num}
            if is_pr:
                issue["pull_request"] = {"url": f"https://api.github.com/repos/acme/widget/pulls/{pr_num}"}
            event_file.write_text(
                json.dumps(
                    {
                        "issue": issue,
                        "comment": {"body": body, "author_association": association},
                    }
                ),
                encoding="utf-8",
            )

        # Non-PR issue comment ignored.
        emit_event(False, "/weld", "OWNER")
        proc, outputs, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "issue_comment", "GITHUB_EVENT_PATH": str(event_file)}
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(outputs["checked-prs"], "0")

        # Non-matching comment ignored.
        emit_event(True, "please check /weld later", "OWNER")
        proc, outputs, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "issue_comment", "GITHUB_EVENT_PATH": str(event_file)}
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(outputs["checked-prs"], "0")

        # Unauthorized commenter blocked.
        emit_event(True, "/weld", "NONE", pr_num=2)
        proc, outputs, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "issue_comment", "GITHUB_EVENT_PATH": str(event_file)}
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(outputs["checked-prs"], "0")
        self.assertEqual(len(self.gh_state.comments[2]), 0)

        # Authorized collaborator on clean PR posts confirmation comment.
        emit_event(True, "/weld", "COLLABORATOR", pr_num=1)
        proc, outputs, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "issue_comment", "GITHUB_EVENT_PATH": str(event_file)}
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(outputs["checked-prs"], "1")
        self.assertIn("No merge conflicts detected", self.gh_state.comments[1][0]["body"])

        # Authorized collaborator invoking /weld on an already-fingerprinted conflicted PR forces refresh.
        proc_push, _, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "push", "INPUT_LABEL": "auto-weld"}
        )
        self.assertEqual(proc_push.returncode, 0, proc_push.stderr)
        self.assertEqual(len(self.gh_state.comments[2]), 1)
        patches_before = sum(1 for m, _ in self.gh_state.requests if m == "PATCH")
        emit_event(True, "/weld", "OWNER", pr_num=2)
        proc_force, outputs_force, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "issue_comment", "GITHUB_EVENT_PATH": str(event_file)}
        )
        self.assertEqual(proc_force.returncode, 0, proc_force.stderr)
        results_force = {row["pr"]: row for row in json.loads(outputs_force["results-json"])}
        self.assertEqual(results_force[2]["status"], "resolved")
        self.assertGreater(
            sum(1 for m, _ in self.gh_state.requests if m == "PATCH"),
            patches_before,
        )

    def test_workflow_dispatch_scans_base_branch_or_single_pr(self) -> None:
        proc, outputs, _ = self.run_action({"GITHUB_EVENT_NAME": "workflow_dispatch"})
        self.assertEqual(proc.returncode, 0, proc.stderr)
        results = {row["pr"]: row for row in json.loads(outputs["results-json"])}
        self.assertEqual(results[1]["status"], "clean")
        self.assertEqual(results[2]["status"], "resolved")
        self.assertEqual(results[3]["status"], "partial")
        self.assertEqual(len(self.gh_state.comments[2]), 1)

        patches_before = sum(1 for m, _ in self.gh_state.requests if m == "PATCH")
        proc2, outputs2, _ = self.run_action(
            {"GITHUB_EVENT_NAME": "workflow_dispatch", "INPUT_PULL_REQUEST": "2"}
        )
        self.assertEqual(proc2.returncode, 0, proc2.stderr)
        results2 = {row["pr"]: row for row in json.loads(outputs2["results-json"])}
        self.assertEqual(set(results2.keys()), {2})
        self.assertEqual(results2[2]["status"], "resolved")
        self.assertGreater(
            sum(1 for m, _ in self.gh_state.requests if m == "PATCH"),
            patches_before,
        )

    def test_shallow_clone_fails_fast_with_fetch_depth_hint(self) -> None:
        shallow = self.root / "shallow"
        git_run(self.root, "clone", "--depth=1", f"file://{self.origin}", str(shallow))
        proc, _, _ = self.run_action({"INPUT_PULL_REQUEST": "2"}, work_dir=shallow)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("fetch-depth: 0", proc.stderr)

    def test_yaml_files_have_no_em_or_en_dashes_and_expected_structure(self) -> None:
        yaml_paths = [
            REPO_ROOT / "action.yml",
            REPO_ROOT / "actions" / "setup" / "action.yml",
            REPO_ROOT / ".github" / "workflows" / "git-weld-on-push.yml",
            REPO_ROOT / ".github" / "workflows" / "git-weld-chatops.yml",
            REPO_ROOT / "examples" / "github-workflows" / "git-weld-on-push.yml",
            REPO_ROOT / "examples" / "github-workflows" / "git-weld-chatops.yml",
        ]
        for path in yaml_paths:
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("\u2014", text, f"em dash found in {path}")
            self.assertNotIn("\u2013", text, f"en dash found in {path}")
            self.assertTrue(text.strip(), f"empty YAML file {path}")


if __name__ == "__main__":
    unittest.main()
