#!/usr/bin/env python3
"""Advisory and helper-PR conflict analysis orchestrator for git-weld GitHub Actions."""

from __future__ import annotations

import hashlib
import json
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from typing import Any

COMMENT_MARKER_PREFIX = "<!-- git-weld-action"
MARKER_RE = re.compile(
    r"<!--\s*git-weld-action(?:\s+fingerprint=([0-9A-Za-z._-]+))?\s*-->"
)
NEXT_LINK_RE = re.compile(r'<([^>]+)>;\s*rel="next"')
EXT_RE = re.compile(r"^[A-Za-z0-9_-]+$")

MAX_COMMENT_CHARS = 60_000
MAX_DIFF_PREVIEW_CHARS = 12_000
MAX_API_PAGES = 10

DEFAULT_EXTENSIONS = "rs,py,go,js,jsx,mjs,cjs,ts,tsx,mts,cts"
DEFAULT_ALLOWED_ASSOCIATIONS = "OWNER,MEMBER,COLLABORATOR"

HARDENED_GIT_FLAGS = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "submodule.recurse=false",
    "-c",
    "filter.lfs.smudge=",
    "-c",
    "filter.lfs.process=",
    "-c",
    "filter.lfs.required=false",
]


class GitHubApiError(RuntimeError):
    def __init__(self, status: int, message: str) -> None:
        super().__init__(f"GitHub API HTTP {status}: {message}")
        self.status = status
        self.message = message


@dataclass
class Config:
    mode: str
    provider: str
    threshold: str
    timeout: str
    extensions: list[str]
    no_cache: bool
    token: str
    repository: str
    api_url: str
    event_name: str
    event_path: str
    ref_name: str
    pull_request: int | None
    base_branch: str
    label: str
    include_drafts: bool
    max_scan_prs: int
    max_prs: int
    allow_forks: bool
    command: str
    allowed_associations: set[str]
    comment: bool
    include_diff: bool
    fail_on_unresolved: bool
    repo_dir: pathlib.Path
    install_dir: str
    runner_temp: pathlib.Path


def parse_bool(value: str | None, name: str) -> bool:
    normalized = (value or "").strip().lower()
    if normalized in ("", "0", "false", "no", "off"):
        return False
    if normalized in ("1", "true", "yes", "on"):
        return True
    raise ValueError(f"invalid boolean value for {name}: {value!r}")


def parse_positive_int(value: str | None, default: int, name: str) -> int:
    raw = (value or "").strip()
    if not raw:
        return default
    parsed = int(raw)
    if parsed <= 0:
        raise ValueError(f"{name} must be a positive integer, got {parsed}")
    return parsed


def parse_extensions(raw: str | None) -> list[str]:
    source = raw if (raw or "").strip() else DEFAULT_EXTENSIONS
    result: list[str] = []
    seen: set[str] = set()
    for part in source.split(","):
        ext = part.strip().lstrip(".")
        if not ext:
            continue
        if not EXT_RE.match(ext):
            raise ValueError(f"invalid file extension: {ext!r}")
        if ext not in seen:
            seen.add(ext)
            result.append(ext)
    if not result:
        raise ValueError("extensions must contain at least one valid extension")
    return result


def load_config() -> Config:
    mode = (os.environ.get("INPUT_MODE") or "comment").strip().lower()
    if mode not in ("comment", "pr"):
        raise ValueError(f"unsupported mode {mode!r} (expected 'comment' or 'pr')")

    raw_pr = (os.environ.get("INPUT_PULL_REQUEST") or "").strip()
    pull_request = parse_positive_int(raw_pr, 0, "pull-request") if raw_pr else None

    raw_assoc = (os.environ.get("INPUT_ALLOWED_ASSOCIATIONS") or "").strip()
    if not raw_assoc:
        raw_assoc = DEFAULT_ALLOWED_ASSOCIATIONS
    allowed_associations = {
        part.strip().upper() for part in raw_assoc.split(",") if part.strip()
    }

    repository = (os.environ.get("GITHUB_REPOSITORY") or "").strip()
    if not repository or "/" not in repository:
        raise ValueError("GITHUB_REPOSITORY must be set to owner/name")

    token = (os.environ.get("INPUT_TOKEN") or "").strip()
    if not token:
        raise ValueError("token input is required")

    runner_temp_raw = (os.environ.get("RUNNER_TEMP") or "").strip()
    runner_temp = pathlib.Path(runner_temp_raw) if runner_temp_raw else pathlib.Path(tempfile.gettempdir())
    runner_temp.mkdir(parents=True, exist_ok=True)

    repo_dir = pathlib.Path((os.environ.get("INPUT_REPO_DIR") or ".").strip()).resolve()
    base_branch = (os.environ.get("INPUT_BASE_BRANCH") or "").strip()
    if base_branch.startswith("refs/heads/"):
        base_branch = base_branch.removeprefix("refs/heads/")
    ref_name = (os.environ.get("GITHUB_REF_NAME") or "").strip()
    if ref_name.startswith("refs/heads/"):
        ref_name = ref_name.removeprefix("refs/heads/")

    return Config(
        mode=mode,
        provider=(os.environ.get("INPUT_PROVIDER") or "manual").strip() or "manual",
        threshold=(os.environ.get("INPUT_THRESHOLD") or "0.95").strip() or "0.95",
        timeout=(os.environ.get("INPUT_TIMEOUT") or "10").strip() or "10",
        extensions=parse_extensions(os.environ.get("INPUT_EXTENSIONS")),
        no_cache=parse_bool(os.environ.get("INPUT_NO_CACHE"), "no-cache"),
        token=token,
        repository=repository,
        api_url=(os.environ.get("GITHUB_API_URL") or "https://api.github.com").rstrip("/"),
        event_name=(os.environ.get("GITHUB_EVENT_NAME") or "").strip(),
        event_path=(os.environ.get("GITHUB_EVENT_PATH") or "").strip(),
        ref_name=ref_name,
        pull_request=pull_request,
        base_branch=base_branch,
        label=(os.environ.get("INPUT_LABEL") or "").strip(),
        include_drafts=parse_bool(os.environ.get("INPUT_INCLUDE_DRAFTS"), "include-drafts"),
        max_scan_prs=parse_positive_int(os.environ.get("INPUT_MAX_SCAN_PRS"), 30, "max-scan-prs"),
        max_prs=parse_positive_int(os.environ.get("INPUT_MAX_PRS"), 10, "max-prs"),
        allow_forks=parse_bool(os.environ.get("INPUT_ALLOW_FORKS"), "allow-forks"),
        command=(os.environ.get("INPUT_COMMAND") or "/weld").strip() or "/weld",
        allowed_associations=allowed_associations,
        comment=parse_bool(os.environ.get("INPUT_COMMENT", "true"), "comment"),
        include_diff=parse_bool(os.environ.get("INPUT_INCLUDE_DIFF", "true"), "include-diff"),
        fail_on_unresolved=parse_bool(
            os.environ.get("INPUT_FAIL_ON_UNRESOLVED"), "fail-on-unresolved"
        ),
        repo_dir=repo_dir,
        install_dir=(os.environ.get("INSTALL_DIR") or "").strip(),
        runner_temp=runner_temp,
    )


class GitHubClient:
    def __init__(self, api_url: str, repository: str, token: str) -> None:
        self.api_url = api_url.rstrip("/")
        self.repository = repository
        self._token = token

    def _request(
        self,
        method: str,
        path_or_url: str,
        payload: dict[str, Any] | None = None,
    ) -> tuple[Any, dict[str, str]]:
        if path_or_url.startswith(("http://", "https://")):
            url = path_or_url
        else:
            url = f"{self.api_url}{path_or_url}"
        data = None
        headers = {
            "Authorization": f"Bearer {self._token}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "git-weld-action",
        }
        if payload is not None:
            data = json.dumps(payload).encode("utf-8")
            headers["Content-Type"] = "application/json"

        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                raw = resp.read()
                resp_headers = {k.lower(): v for k, v in resp.headers.items()}
                parsed = json.loads(raw.decode("utf-8")) if raw else None
                return parsed, resp_headers
        except urllib.error.HTTPError as exc:
            body_text = exc.read().decode("utf-8", errors="replace").strip()
            raise GitHubApiError(exc.code, body_text or exc.reason) from None

    def _paginate(self, path: str, max_items: int | None = None) -> list[dict[str, Any]]:
        items: list[dict[str, Any]] = []
        next_url: str | None = path
        pages = 0
        while next_url and pages < MAX_API_PAGES:
            pages += 1
            data, headers = self._request("GET", next_url)
            if not isinstance(data, list):
                break
            items.extend(data)
            if max_items is not None and len(items) >= max_items:
                return items[:max_items]
            link = headers.get("link", "")
            match = NEXT_LINK_RE.search(link)
            next_url = match.group(1) if match else None
        return items

    def get_pull(self, pr_number: int) -> dict[str, Any]:
        data, _ = self._request("GET", f"/repos/{self.repository}/pulls/{pr_number}")
        return data

    def list_open_pulls(self, base_branch: str, raw_limit: int) -> list[dict[str, Any]]:
        params = urllib.parse.urlencode(
            {
                "state": "open",
                "base": base_branch,
                "sort": "updated",
                "direction": "desc",
                "per_page": 100,
            }
        )
        return self._paginate(f"/repos/{self.repository}/pulls?{params}", max_items=raw_limit)

    def list_issue_comments(self, pr_number: int) -> list[dict[str, Any]]:
        params = urllib.parse.urlencode({"per_page": 100})
        return self._paginate(
            f"/repos/{self.repository}/issues/{pr_number}/comments?{params}"
        )

    def create_issue_comment(self, pr_number: int, body: str) -> dict[str, Any]:
        data, _ = self._request(
            "POST",
            f"/repos/{self.repository}/issues/{pr_number}/comments",
            {"body": body},
        )
        return data

    def update_issue_comment(self, comment_id: int, body: str) -> dict[str, Any]:
        data, _ = self._request(
            "PATCH",
            f"/repos/{self.repository}/issues/comments/{comment_id}",
            {"body": body},
        )
        return data

    def list_open_pulls_for_head(
        self, head_owner: str, head_branch: str, base_branch: str
    ) -> list[dict[str, Any]]:
        params = urllib.parse.urlencode(
            {
                "state": "open",
                "head": f"{head_owner}:{head_branch}",
                "base": base_branch,
                "per_page": 20,
            }
        )
        return self._paginate(f"/repos/{self.repository}/pulls?{params}", max_items=20)

    def create_pull(
        self, title: str, head: str, base: str, body: str
    ) -> dict[str, Any]:
        data, _ = self._request(
            "POST",
            f"/repos/{self.repository}/pulls",
            {"title": title, "head": head, "base": base, "body": body},
        )
        return data

    def update_pull(self, pr_number: int, body: str) -> dict[str, Any]:
        data, _ = self._request(
            "PATCH",
            f"/repos/{self.repository}/pulls/{pr_number}",
            {"body": body},
        )
        return data


def is_fork_pr(pr: dict[str, Any]) -> bool:
    head_repo = (pr.get("head") or {}).get("repo")
    base_repo = (pr.get("base") or {}).get("repo")
    if not head_repo or not base_repo:
        return True
    head_name = (head_repo.get("full_name") or "").lower()
    base_name = (base_repo.get("full_name") or "").lower()
    return not head_name or head_name != base_name


def has_label(pr: dict[str, Any], label_name: str) -> bool:
    if not label_name:
        return True
    target = label_name.lower()
    return any((lbl.get("name") or "").lower() == target for lbl in pr.get("labels") or [])


def extract_comment_marker(comments: list[dict[str, Any]]) -> tuple[int | None, str | None]:
    for comment in comments:
        body = comment.get("body") or ""
        match = MARKER_RE.search(body)
        if match:
            return int(comment["id"]), match.group(1)
    return None, None


def run_git(
    repo_dir: pathlib.Path,
    args: list[str],
    env: dict[str, str] | None = None,
    check: bool = False,
) -> subprocess.CompletedProcess[bytes]:
    cmd = ["git", *HARDENED_GIT_FLAGS, "-C", str(repo_dir), *args]
    return subprocess.run(
        cmd,
        env=env,
        capture_output=True,
        check=check,
    )


def find_git_weld_bin(config: Config) -> str:
    if config.install_dir:
        exe = "git-weld.exe" if os.name == "nt" else "git-weld"
        candidate = pathlib.Path(config.install_dir) / exe
        if candidate.is_file():
            return str(candidate)
    found = shutil.which("git-weld")
    if found:
        return found
    raise RuntimeError("git-weld binary not found on PATH or in INSTALL_DIR")


def build_driver_env(config: Config, log_path: pathlib.Path) -> dict[str, str]:
    env = os.environ.copy()
    if config.install_dir:
        existing_path = env.get("PATH", "")
        env["PATH"] = (
            f"{config.install_dir}{os.pathsep}{existing_path}"
            if existing_path
            else config.install_dir
        )
    env["WELD_PROVIDER"] = config.provider
    env["WELD_THRESHOLD"] = config.threshold
    env["WELD_TIMEOUT"] = config.timeout
    env["WELD_NO_CACHE"] = "1" if config.no_cache else "0"
    env["WELD_DRY_RUN"] = "0"
    env["WELD_LOG_PATH"] = str(log_path)
    env["GIT_TERMINAL_PROMPT"] = "0"
    return env


def parse_merge_tree_conflicts(stdout: bytes) -> list[str]:
    """Parse NUL-delimited conflict stage tuples from `git merge-tree --write-tree -z --no-messages`."""
    parts = stdout.split(b"\0")
    if len(parts) <= 1:
        return []
    tuples: list[str] = []
    for raw in parts[1:]:
        if not raw:
            continue
        tuples.append(raw.decode("utf-8", errors="surrogateescape"))
    tuples.sort()
    return tuples


def compute_conflict_fingerprint(tuples: list[str], config: Config) -> str:
    payload = json.dumps(
        {
            "tuples": sorted(tuples),
            "provider": config.provider,
            "threshold": config.threshold,
            "mode": config.mode,
            "extensions": config.extensions,
        },
        sort_keys=True,
        separators=(",", ":"),
    )
    return hashlib.sha256(payload.encode("utf-8", errors="surrogateescape")).hexdigest()[:24]


def fenced_block(content: str, lang: str = "") -> str:
    max_run = 0
    run = 0
    for ch in content:
        if ch == "`":
            run += 1
            if run > max_run:
                max_run = run
        else:
            run = 0
    fence = "`" * max(3, max_run + 1)
    return f"{fence}{lang}\n{content.rstrip()}\n{fence}"


def build_sticky_comment(
    *,
    fingerprint: str,
    head_ref: str,
    head_sha: str,
    base_ref: str,
    base_sha: str,
    markdown_report: str,
    diff_preview: str | None,
    patch_file: pathlib.Path | None,
    helper_pr: dict[str, Any] | None,
    fallback_note: str | None,
    clean_message: str | None = None,
) -> str:
    timestamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    short_head = head_sha[:7]
    short_base = base_sha[:7]

    header_lines = [
        f"{COMMENT_MARKER_PREFIX} fingerprint={fingerprint} -->",
        "## git-weld Merge Conflict Analysis",
        "",
        f"Compared `{head_ref}@{short_head}` against `{base_ref}@{short_base}` at `{timestamp}`.",
        "",
    ]

    if clean_message:
        header_lines.append(clean_message)
        return "\n".join(header_lines).rstrip() + "\n"

    if helper_pr:
        pr_url = helper_pr.get("html_url", "")
        pr_num = helper_pr.get("number", "")
        header_lines.append(
            f"Helper pull request opened to apply this verified merge: "
            f"[#{pr_num}]({pr_url}) (merge it into `{head_ref}` to trigger CI)."
        )
        header_lines.append("")

    if fallback_note:
        header_lines.append(f"> Note: {fallback_note}")
        header_lines.append("")

    local_apply = "\n".join(
        [
            "<details>",
            "<summary>Apply locally with git-weld</summary>",
            "",
            "```sh",
            f"git fetch origin {shlex.quote(base_ref)} {shlex.quote(head_ref)}",
            f"git checkout {shlex.quote(head_ref)}",
            f"git merge --no-edit origin/{shlex.quote(base_ref)}",
            "```",
            "",
            "Ensure `git-weld` is installed and initialized with `git-weld init` first.",
            "</details>",
        ]
    )

    diff_section = ""
    if diff_preview:
        diff_section = "\n".join(
            [
                "",
                "<details>",
                "<summary>Resolved diff preview</summary>",
                "",
                fenced_block(diff_preview, "diff"),
                "",
                "</details>",
            ]
        )
    elif patch_file:
        diff_section = f"\n\nPatch file written to `{patch_file.name}`."

    header = "\n".join(header_lines)
    body = f"{header}\n{markdown_report.rstrip()}{diff_section}\n\n{local_apply}\n"
    if len(body) <= MAX_COMMENT_CHARS:
        return body

    # Drop inline diff preview first before truncating report text.
    fallback_diff = (
        f"\n\nResolved diff preview omitted to stay under GitHub comment size limits "
        f"(see `{patch_file.name}`)."
        if patch_file
        else ""
    )
    body = f"{header}\n{markdown_report.rstrip()}{fallback_diff}\n\n{local_apply}\n"
    if len(body) <= MAX_COMMENT_CHARS:
        return body

    allowance = max(200, MAX_COMMENT_CHARS - len(header) - len(local_apply) - 120)
    truncated_report = markdown_report[:allowance].rstrip()
    return (
        f"{header}\n{truncated_report}\n\n"
        "... (report truncated to fit GitHub comment size limit)\n\n"
        f"{local_apply}\n"
    )


def upsert_sticky_comment(
    gh: GitHubClient,
    pr_number: int,
    body: str,
    comment_cache: dict[int, list[dict[str, Any]]],
) -> None:
    comments = comment_cache.get(pr_number)
    if comments is None:
        comments = gh.list_issue_comments(pr_number)
        comment_cache[pr_number] = comments
    comment_id, _ = extract_comment_marker(comments)
    if comment_id is not None:
        updated = gh.update_issue_comment(comment_id, body)
        for idx, entry in enumerate(comments):
            if int(entry["id"]) == comment_id:
                comments[idx] = updated
                break
    else:
        created = gh.create_issue_comment(pr_number, body)
        comments.append(created)


def resolve_candidates(
    config: Config, gh: GitHubClient
) -> tuple[list[dict[str, Any]], bool, bool, str | None]:
    """Return `(candidates, is_explicit, force_refresh, base_override)`."""
    if config.pull_request is not None:
        pr = gh.get_pull(config.pull_request)
        if pr.get("state") != "open":
            print(f"PR #{config.pull_request} is not open; skipping.")
            return [], True, True, None
        if is_fork_pr(pr) and not config.allow_forks:
            print(f"PR #{config.pull_request} comes from a fork and allow-forks is false; skipping.")
            return [], True, True, None
        return [pr], True, True, (pr.get("base") or {}).get("ref")

    if config.event_name == "issue_comment":
        if not config.event_path:
            raise ValueError("GITHUB_EVENT_PATH is required for issue_comment events")
        event = json.loads(pathlib.Path(config.event_path).read_text(encoding="utf-8"))
        issue = event.get("issue") or {}
        if not issue.get("pull_request"):
            print("Comment is not on a pull request; skipping.")
            return [], True, True, None
        comment = event.get("comment") or {}
        body = comment.get("body") or ""
        pattern = re.compile(rf"^\s*{re.escape(config.command)}(\s|$)", re.MULTILINE)
        if not pattern.search(body):
            print(f"Comment does not contain standalone {config.command!r} command; skipping.")
            return [], True, True, None
        association = (comment.get("author_association") or "").upper()
        if association not in config.allowed_associations:
            print(
                f"Commenter association {association!r} is not in allowed-associations "
                f"({','.join(sorted(config.allowed_associations))}); skipping."
            )
            return [], True, True, None
        pr_number = int(issue["number"])
        pr = gh.get_pull(pr_number)
        if pr.get("state") != "open":
            print(f"PR #{pr_number} is not open; skipping.")
            return [], True, True, None
        if is_fork_pr(pr) and not config.allow_forks:
            print(f"PR #{pr_number} comes from a fork and allow-forks is false; skipping.")
            return [], True, True, None
        return [pr], True, True, (pr.get("base") or {}).get("ref")

    if config.event_name in ("push", "workflow_dispatch"):
        base_branch = config.base_branch or config.ref_name
        if not base_branch:
            raise ValueError(f"cannot determine base branch for {config.event_name} event")
        raw_limit = max(config.max_scan_prs * 3, 100)
        pulls = gh.list_open_pulls(base_branch, raw_limit=raw_limit)
        candidates: list[dict[str, Any]] = []
        for pr in pulls:
            if pr.get("draft") and not config.include_drafts:
                continue
            if is_fork_pr(pr) and not config.allow_forks:
                continue
            if not has_label(pr, config.label):
                continue
            candidates.append(pr)
            if len(candidates) >= config.max_scan_prs:
                break
        return candidates, False, False, base_branch

    raise ValueError(
        f"unsupported trigger event {config.event_name!r}; "
        "use 'push', 'workflow_dispatch', 'issue_comment', or pass the 'pull-request' input"
    )


def fetch_refs(
    repo_dir: pathlib.Path, base_ref: str, pr_numbers: list[int]
) -> tuple[bool, set[int]]:
    """Fetch base branch and PR heads in one batched call, falling back individually if needed."""
    base_spec = f"+refs/heads/{base_ref}:refs/remotes/git-weld-base/{base_ref}"
    pr_specs = [f"+refs/pull/{num}/head:refs/remotes/git-weld-pr/{num}" for num in pr_numbers]
    batched = run_git(repo_dir, ["fetch", "--no-tags", "origin", base_spec, *pr_specs])
    if batched.returncode == 0:
        return True, set(pr_numbers)

    base_only = run_git(repo_dir, ["fetch", "--no-tags", "origin", base_spec])
    if base_only.returncode != 0:
        err = base_only.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"failed to fetch base branch {base_ref!r}: {err}")

    fetched: set[int] = set()
    for num in pr_numbers:
        spec = f"+refs/pull/{num}/head:refs/remotes/git-weld-pr/{num}"
        res = run_git(repo_dir, ["fetch", "--no-tags", "origin", spec])
        if res.returncode == 0:
            fetched.add(num)
        else:
            err = res.stderr.decode("utf-8", errors="replace").strip()
            print(f"::warning::Failed to fetch refs/pull/{num}/head: {err}", file=sys.stderr)
    return True, fetched


def check_shallow_and_merge_base(
    repo_dir: pathlib.Path, head_oid: str, base_oid: str
) -> bool:
    mb = run_git(repo_dir, ["merge-base", head_oid, base_oid])
    if mb.returncode == 0:
        return True
    shallow = run_git(repo_dir, ["rev-parse", "--is-shallow-repository"])
    is_shallow = shallow.returncode == 0 and shallow.stdout.decode("utf-8", errors="replace").strip() == "true"
    if is_shallow:
        raise RuntimeError(
            "repository checkout is shallow and lacks the merge base required for conflict analysis. "
            "Set `fetch-depth: 0` on actions/checkout and re-run."
        )
    return False


def create_helper_pr(
    *,
    config: Config,
    gh: GitHubClient,
    wt_dir: pathlib.Path,
    pr: dict[str, Any],
    base_ref: str,
    head_ref: str,
    markdown_report: str,
) -> tuple[dict[str, Any] | None, str | None]:
    pr_num = int(pr["number"])
    helper_branch = f"git-weld/pr-{pr_num}"
    if not helper_branch.startswith("git-weld/pr-"):
        raise AssertionError("helper branch must stay under git-weld/pr-*")

    commit_res = run_git(
        wt_dir,
        [
            "-c",
            "user.name=git-weld[bot]",
            "-c",
            "user.email=github-actions[bot]@users.noreply.github.com",
            "commit",
            "--no-verify",
            "-m",
            f"Merge branch '{base_ref}' into {head_ref} (resolved by git-weld)",
            "-m",
            "Automated semantic conflict resolution verified with tree-sitter syntax checks.",
        ],
    )
    if commit_res.returncode != 0:
        err = commit_res.stderr.decode("utf-8", errors="replace").strip()
        return None, f"Failed to commit helper merge for PR #{pr_num}: {err}"

    push_env = os.environ.copy()
    push_env["GIT_TERMINAL_PROMPT"] = "0"
    push_res = run_git(
        wt_dir,
        ["push", "--force", "origin", f"HEAD:refs/heads/{helper_branch}"],
        env=push_env,
    )
    if push_res.returncode != 0:
        err = push_res.stderr.decode("utf-8", errors="replace").strip()
        return None, (
            f"Could not push helper branch `{helper_branch}` (check `contents: write` permission): "
            f"{err}"
        )

    owner = config.repository.split("/", 1)[0]
    helper_body = (
        f"Automated semantic merge resolving conflicts between `{head_ref}` and `{base_ref}` "
        f"for #{pr_num}.\n\n{markdown_report.rstrip()}\n"
    )
    if len(helper_body) > MAX_COMMENT_CHARS:
        helper_body = helper_body[: MAX_COMMENT_CHARS - 64].rstrip() + "\n\n... (truncated)\n"

    existing = gh.list_open_pulls_for_head(owner, helper_branch, head_ref)
    if existing:
        updated = gh.update_pull(int(existing[0]["number"]), helper_body)
        return updated, None

    try:
        created = gh.create_pull(
            title=f"chore(git-weld): resolve merge conflicts for #{pr_num}",
            head=helper_branch,
            base=head_ref,
            body=helper_body,
        )
        return created, None
    except GitHubApiError as exc:
        if exc.status == 403:
            print(
                f"::warning::Cannot create helper PR for #{pr_num} (HTTP 403). "
                "Enable 'Allow GitHub Actions to create and approve pull requests' in "
                "Settings > Actions > General, or keep mode: comment.",
                file=sys.stderr,
            )
            return None, (
                "Helper pull request creation returned HTTP 403. Enable "
                "'Allow GitHub Actions to create and approve pull requests' in "
                "Settings > Actions > General (falling back to comment mode)."
            )
        raise


def write_outputs(outputs: dict[str, str]) -> None:
    output_file = os.environ.get("GITHUB_OUTPUT", "").strip()
    if not output_file:
        return
    with open(output_file, "a", encoding="utf-8") as handle:
        for key, value in outputs.items():
            delimiter = "GIT_WELD_EOF"
            while delimiter in value:
                delimiter += "_"
            handle.write(f"{key}<<{delimiter}\n{value}\n{delimiter}\n")


def append_step_summary(results: list[dict[str, Any]], config: Config) -> None:
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY", "").strip()
    if not summary_path:
        return
    lines = [
        "## git-weld PR Conflict Analysis",
        "",
        f"Mode: `{config.mode}` | Provider: `{config.provider}` | Threshold: `{config.threshold}`",
        "",
        "| PR | Status | Resolved Chunks | Manual Chunks | Unmerged Files | Notes |",
        "|---:|--------|----------------:|--------------:|---------------:|-------|",
    ]
    for row in results:
        note = str(row.get("note", "")).replace("|", r"\|").replace("\n", " ")
        lines.append(
            f"| #{row['pr']} | {row['status']} | {row.get('resolved_chunks', 0)} | "
            f"{row.get('unresolved_chunks', 0)} | {row.get('unmerged_files', 0)} | {note} |"
        )
    with open(summary_path, "a", encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n")


def main() -> int:
    config = load_config()
    gh = GitHubClient(config.api_url, config.repository, config.token)
    git_weld_bin = find_git_weld_bin(config)

    candidates, is_explicit, force_refresh, base_override = resolve_candidates(config, gh)
    patches_dir = config.runner_temp / "git-weld-patches"
    results: list[dict[str, Any]] = []
    comment_cache: dict[int, list[dict[str, Any]]] = {}

    checked_prs = 0
    conflicted_prs = 0
    resolvable_prs = 0
    manual_prs = 0
    helper_prs = 0
    evaluated_prs = 0

    if not candidates:
        write_outputs(
            {
                "checked-prs": "0",
                "conflicted-prs": "0",
                "resolvable-prs": "0",
                "manual-prs": "0",
                "helper-prs": "0",
                "patches-dir": str(patches_dir),
                "results-json": "[]",
            }
        )
        return 0

    base_refs: dict[str, list[dict[str, Any]]] = {}
    for pr in candidates:
        ref = base_override or (pr.get("base") or {}).get("ref") or config.ref_name
        base_refs.setdefault(ref, []).append(pr)

    attrs_file = config.runner_temp / f"git-weld-attributes-{os.getpid()}"
    attrs_content = "".join(f"*.{ext} merge=git-weld\n" for ext in config.extensions)
    attrs_file.write_text(attrs_content, encoding="utf-8")

    try:
        for base_ref, group in base_refs.items():
            pr_nums = [int(pr["number"]) for pr in group]
            _, fetched_nums = fetch_refs(config.repo_dir, base_ref, pr_nums)
            base_oid = run_git(
                config.repo_dir,
                ["rev-parse", f"refs/remotes/git-weld-base/{base_ref}"],
                check=True,
            ).stdout.decode("utf-8").strip()

            for pr in group:
                pr_num = int(pr["number"])
                head_ref = (pr.get("head") or {}).get("ref") or f"pr-{pr_num}"
                if pr_num not in fetched_nums:
                    results.append({"pr": pr_num, "status": "skipped", "note": "fetch failed"})
                    continue

                head_oid = run_git(
                    config.repo_dir,
                    ["rev-parse", f"refs/remotes/git-weld-pr/{pr_num}"],
                    check=True,
                ).stdout.decode("utf-8").strip()
                checked_prs += 1

                if not check_shallow_and_merge_base(config.repo_dir, head_oid, base_oid):
                    results.append(
                        {"pr": pr_num, "status": "skipped", "note": "unrelated histories"}
                    )
                    continue

                merge_tree = run_git(
                    config.repo_dir,
                    ["merge-tree", "--write-tree", "-z", "--no-messages", head_oid, base_oid],
                )
                if merge_tree.returncode == 0:
                    results.append({"pr": pr_num, "status": "clean", "note": "no conflicts"})
                    if is_explicit and config.comment:
                        fp = f"clean-{head_oid[:7]}-{base_oid[:7]}"
                        body = build_sticky_comment(
                            fingerprint=fp,
                            head_ref=head_ref,
                            head_sha=head_oid,
                            base_ref=base_ref,
                            base_sha=base_oid,
                            markdown_report="",
                            diff_preview=None,
                            patch_file=None,
                            helper_pr=None,
                            fallback_note=None,
                            clean_message=(
                                f"No merge conflicts detected between `{head_ref}` and `{base_ref}`."
                            ),
                        )
                        upsert_sticky_comment(gh, pr_num, body, comment_cache)
                    continue

                if merge_tree.returncode != 1:
                    err = merge_tree.stderr.decode("utf-8", errors="replace").strip()
                    results.append({"pr": pr_num, "status": "skipped", "note": err})
                    continue

                conflicted_prs += 1
                conflict_tuples = parse_merge_tree_conflicts(merge_tree.stdout)
                fingerprint = compute_conflict_fingerprint(conflict_tuples, config)

                existing_comment_id: int | None = None
                existing_fp: str | None = None
                if config.comment:
                    comments = gh.list_issue_comments(pr_num)
                    comment_cache[pr_num] = comments
                    existing_comment_id, existing_fp = extract_comment_marker(comments)
                    if not force_refresh and existing_fp == fingerprint:
                        results.append(
                            {
                                "pr": pr_num,
                                "status": "unchanged",
                                "note": "conflict fingerprint unchanged",
                            }
                        )
                        continue

                if evaluated_prs >= config.max_prs:
                    print(
                        f"::notice::Reached max-prs evaluation budget ({config.max_prs}); "
                        f"deferring PR #{pr_num}."
                    )
                    results.append(
                        {"pr": pr_num, "status": "deferred", "note": "max-prs budget reached"}
                    )
                    continue

                evaluated_prs += 1
                work_root = pathlib.Path(
                    tempfile.mkdtemp(prefix=f"git-weld-pr-{pr_num}-", dir=config.runner_temp)
                )
                wt_dir = work_root / "wt"
                temp_log = work_root / "git-weld.log"
                try:
                    add_res = run_git(
                        config.repo_dir,
                        ["worktree", "add", "--detach", str(wt_dir), head_oid],
                    )
                    if add_res.returncode != 0:
                        err = add_res.stderr.decode("utf-8", errors="replace").strip()
                        raise RuntimeError(f"failed to create worktree for PR #{pr_num}: {err}")

                    driver_env = build_driver_env(config, temp_log)
                    driver_cmd = (
                        "git-weld -o %O -a %A -b %B -p %P -l %L "
                        "--base-label %S --ours-label %X --theirs-label %Y"
                    )
                    merge_res = run_git(
                        wt_dir,
                        [
                            "-c",
                            f"core.attributesFile={attrs_file}",
                            "-c",
                            "merge.git-weld.name=git-weld Semantic Merge Driver",
                            "-c",
                            f"merge.git-weld.driver={driver_cmd}",
                            "-c",
                            "merge.git-weld.recursive=binary",
                            "merge",
                            "--no-commit",
                            "--no-ff",
                            base_oid,
                        ],
                        env=driver_env,
                    )

                    json_proc = subprocess.run(
                        [
                            git_weld_bin,
                            "report",
                            "--repo",
                            str(wt_dir),
                            "--log-path",
                            str(temp_log),
                            "--allow-missing",
                            "--format",
                            "json",
                        ],
                        capture_output=True,
                        text=True,
                        check=True,
                        env=driver_env,
                    )
                    report = json.loads(json_proc.stdout)

                    md_proc = subprocess.run(
                        [
                            git_weld_bin,
                            "report",
                            "--repo",
                            str(wt_dir),
                            "--log-path",
                            str(temp_log),
                            "--allow-missing",
                            "--format",
                            "markdown",
                        ],
                        capture_output=True,
                        text=True,
                        check=True,
                        env=driver_env,
                    )
                    markdown_report = md_proc.stdout

                    total_chunks = int(report.get("total_chunks", 0))
                    resolved_chunks = int(report.get("resolved_chunks", 0))
                    unresolved_chunks = int(report.get("unresolved_chunks", 0))
                    combined_count = int(report.get("combined_items_count", 0))
                    unmerged_count = len(report.get("unmerged_files") or [])
                    is_clean_resolution = (
                        merge_res.returncode == 0
                        and bool(report.get("all_resolved"))
                        and total_chunks > 0
                    )

                    if (
                        not is_explicit
                        and total_chunks == 0
                        and combined_count == 0
                        and existing_comment_id is None
                    ):
                        results.append(
                            {
                                "pr": pr_num,
                                "status": "skipped_unsupported",
                                "resolved_chunks": 0,
                                "unresolved_chunks": 0,
                                "unmerged_files": unmerged_count,
                                "note": "unsupported files only",
                            }
                        )
                        continue

                    patch_file: pathlib.Path | None = None
                    diff_preview: str | None = None
                    if resolved_chunks > 0:
                        resolved_files = sorted(
                            {
                                entry["file"]
                                for entry in report.get("decisions") or []
                                if entry.get("resolved")
                            }
                        )
                        if resolved_files:
                            diff_res = run_git(wt_dir, ["diff", "HEAD", "--", *resolved_files])
                            patch_text = diff_res.stdout.decode("utf-8", errors="replace")
                            if patch_text.strip():
                                patches_dir.mkdir(parents=True, exist_ok=True)
                                patch_file = patches_dir / f"pr-{pr_num}.patch"
                                patch_file.write_text(patch_text, encoding="utf-8")
                                if config.include_diff:
                                    if len(patch_text) > MAX_DIFF_PREVIEW_CHARS:
                                        diff_preview = (
                                            patch_text[:MAX_DIFF_PREVIEW_CHARS].rstrip()
                                            + "\n... (diff truncated; see patch artifact)"
                                        )
                                    else:
                                        diff_preview = patch_text

                    helper_pr: dict[str, Any] | None = None
                    fallback_note: str | None = None
                    if config.mode == "pr" and is_clean_resolution:
                        if is_fork_pr(pr):
                            fallback_note = (
                                "PR originates from a fork; helper pull request creation is disabled."
                            )
                        else:
                            helper_pr, fallback_note = create_helper_pr(
                                config=config,
                                gh=gh,
                                wt_dir=wt_dir,
                                pr=pr,
                                base_ref=base_ref,
                                head_ref=head_ref,
                                markdown_report=markdown_report,
                            )
                            if helper_pr:
                                helper_prs += 1

                    if is_clean_resolution:
                        status = "resolved"
                        resolvable_prs += 1
                    elif resolved_chunks > 0:
                        status = "partial"
                        manual_prs += 1
                    else:
                        status = "manual"
                        manual_prs += 1

                    note = (
                        f"helper PR #{helper_pr['number']}"
                        if helper_pr
                        else (fallback_note or "")
                    )
                    results.append(
                        {
                            "pr": pr_num,
                            "status": status,
                            "resolved_chunks": resolved_chunks,
                            "unresolved_chunks": unresolved_chunks,
                            "unmerged_files": unmerged_count,
                            "fingerprint": fingerprint,
                            "note": note,
                        }
                    )

                    if config.comment:
                        body = build_sticky_comment(
                            fingerprint=fingerprint,
                            head_ref=head_ref,
                            head_sha=head_oid,
                            base_ref=base_ref,
                            base_sha=base_oid,
                            markdown_report=markdown_report,
                            diff_preview=diff_preview,
                            patch_file=patch_file,
                            helper_pr=helper_pr,
                            fallback_note=fallback_note,
                        )
                        upsert_sticky_comment(gh, pr_num, body, comment_cache)
                finally:
                    run_git(config.repo_dir, ["worktree", "remove", "--force", str(wt_dir)])
                    shutil.rmtree(work_root, ignore_errors=True)
    finally:
        attrs_file.unlink(missing_ok=True)

    if not config.no_cache:
        subprocess.run(
            [git_weld_bin, "cache", "prune"],
            cwd=str(config.repo_dir),
            capture_output=True,
            check=False,
        )

    write_outputs(
        {
            "checked-prs": str(checked_prs),
            "conflicted-prs": str(conflicted_prs),
            "resolvable-prs": str(resolvable_prs),
            "manual-prs": str(manual_prs),
            "helper-prs": str(helper_prs),
            "patches-dir": str(patches_dir),
            "results-json": json.dumps(results),
        }
    )
    append_step_summary(results, config)

    if config.fail_on_unresolved and manual_prs > 0:
        print(
            f"::error::{manual_prs} conflicted pull request(s) still require manual resolution.",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:  # noqa: BLE001
        print(f"git-weld action error: {exc}", file=sys.stderr)
        raise SystemExit(1)
