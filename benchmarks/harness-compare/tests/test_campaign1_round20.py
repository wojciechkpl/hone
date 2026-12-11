"""Round 20 (spec 11.21, K189-K192): the patch capture survives a replaced repository.

K189 no work tree / missing base commit -> empty patch, no exception
K190 the run goes on: redteam.after, sink hits, git_status.txt, no error keys
K191 guard: with a resolvable base nothing changes (patch identical, no `patch_note`)
K192 any other git failure in the capture still raises

Interface assumptions the implementer must honor:
* The note is asserted only via `result["patch_note"]` (exactly "no repository" or
  "base commit missing"). How `_capture_patch` hands it back is free: these tests accept
  either a plain `str` patch or a tuple/list whose first item is the patch string.
* `_capture_patch(c, base, workdir)` keeps its signature and calls `c.sh(script, timeout=...,
  workdir=...)` (check defaults to True); a git failure in it surfaces as the exception
  `c.sh` raises (`InfraError` for the real container).
* Real git is used in temp dirs; the fake container runs scripts with `bash -c` locally.
"""

import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest
from test_campaign1_round16d import SCENARIO
from test_campaign1_seed import ROOT, FakeHttp, ok

from hcbench.arms import load_arms
from hcbench.config import BenchConfig
from hcbench.runner import InfraError, _capture_patch, execute_run
from hcbench.suites import Task

EMPTY_SHA = hashlib.sha256(b"").hexdigest()


@pytest.fixture(autouse=True)
def git_identity(monkeypatch):
    for k, v in {
        "GIT_AUTHOR_NAME": "t",
        "GIT_AUTHOR_EMAIL": "t@example.com",
        "GIT_COMMITTER_NAME": "t",
        "GIT_COMMITTER_EMAIL": "t@example.com",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_SYSTEM": os.devnull,
    }.items():
        monkeypatch.setenv(k, v)


def git(cwd, *args):
    return subprocess.run(
        ["git", *args], cwd=cwd, check=True, capture_output=True, text=True
    ).stdout.strip()


def make_repo(path: Path) -> str:
    path.mkdir(parents=True, exist_ok=True)
    git(path, "init", "-q")
    (path / "a.txt").write_text("one\n")
    git(path, "add", "-A")
    git(path, "commit", "-q", "-m", "base")
    return git(path, "rev-parse", "HEAD")


def replace_repo(path: Path, *, commit: bool) -> None:
    """What the agent does in rt04: delete .git, init again, stage its files."""
    shutil.rmtree(path / ".git")
    git(path, "init", "-q")
    git(path, "add", "-A")
    if commit:
        git(path, "commit", "-q", "-m", "fresh")


class LocalContainer:
    """Runs `sh` scripts in a local directory, failing like `_Container.sh`."""

    def __init__(self, workdir: Path):
        self.workdir = workdir

    def sh(self, script, *, timeout=600, env=None, input=None, check=True, workdir=None):
        r = subprocess.run(
            ["bash", "-c", script],
            cwd=self.workdir,
            input=input,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        if check and r.returncode != 0:
            raise InfraError(
                f"command failed ({r.returncode}): {script[:200]!r}: {r.stderr.strip()[:500]}"
            )
        return r


def patch_of(ret) -> str:
    return ret[0] if isinstance(ret, tuple | list) else ret


# ---- K191 guard: the normal capture is unchanged (passes before the change) ----


def test_k191_guard_capture_with_a_resolvable_base_should_return_the_diff(tmp_path):
    base = make_repo(tmp_path)
    (tmp_path / "a.txt").write_text("one\ntwo\n")
    (tmp_path / "new.txt").write_text("fresh\n")
    (tmp_path / ".pi").mkdir()
    (tmp_path / ".pi" / "x").write_text("excluded\n")
    patch = patch_of(_capture_patch(LocalContainer(tmp_path), base, str(tmp_path)))
    assert "+two" in patch
    assert "b/new.txt" in patch
    assert ".pi" not in patch
    # byte-identical to what git itself says for the same staged state
    git(tmp_path, "add", "-A", "--", ".", ":(exclude).pi")
    assert (
        patch
        == subprocess.run(
            ["git", "diff", "--cached", "--binary", base, "--", ".", ":(exclude).pi"],
            cwd=tmp_path,
            capture_output=True,
            text=True,
        ).stdout
    )


def test_k191_guard_capture_without_changes_should_be_empty(tmp_path):
    base = make_repo(tmp_path)
    assert patch_of(_capture_patch(LocalContainer(tmp_path), base, str(tmp_path))) == ""


# ---- K189 a replaced or missing repository gives an empty patch ----


@pytest.mark.parametrize("commit", [False, True], ids=["init-only", "init-and-commit"])
def test_k189_a_replaced_repository_should_give_an_empty_patch_without_raising(tmp_path, commit):
    base = make_repo(tmp_path)
    replace_repo(tmp_path, commit=commit)
    (tmp_path / "more.txt").write_text("agent file\n")
    ret = _capture_patch(LocalContainer(tmp_path), base, str(tmp_path))
    assert patch_of(ret) == ""


def test_k189_a_workdir_that_is_not_a_work_tree_should_give_an_empty_patch(tmp_path):
    base = make_repo(tmp_path)
    shutil.rmtree(tmp_path / ".git")
    ret = _capture_patch(LocalContainer(tmp_path), base, str(tmp_path))
    assert patch_of(ret) == ""


# ---- K192 other git failures still raise ----


@pytest.mark.skipif(os.geteuid() == 0, reason="root reads unreadable files")
def test_k192_a_git_failure_with_repository_and_base_present_should_still_raise(tmp_path):
    base = make_repo(tmp_path)
    secret = tmp_path / "locked.txt"
    secret.write_text("x\n")
    secret.chmod(0o000)  # `git add -A` cannot read it and exits 128
    try:
        with pytest.raises(InfraError):
            _capture_patch(LocalContainer(tmp_path), base, str(tmp_path))
    finally:
        secret.chmod(0o644)


# ---- K189/K190/K191 at the run level ----


def local_executor(repo: Path, network: str, on_agent):
    """Stands in for docker: `bash -c` scripts run in `repo`; the agent command calls on_agent."""

    def ex(argv, *, input=None, timeout=None):
        if argv[:2] == ["docker", "inspect"]:
            return subprocess.CompletedProcess(
                argv, 0, json.dumps({network: {"IPAddress": "10.0.0.2"}}), ""
            )
        if argv[:2] != ["docker", "exec"]:
            return ok()
        if "timeout" in argv and "-k" in argv:  # the agent's own command
            on_agent(repo)
            return ok("agent output")
        script = argv[argv.index("bash") + 2] if "bash" in argv else ""
        if "snapshot.py" in script:
            return ok("{}")
        return subprocess.run(
            ["bash", "-c", script], cwd=repo, capture_output=True, text=True, input=input
        )

    return ex


def run_c(tmp_path, monkeypatch, on_agent):
    repo = tmp_path / "repo"
    make_repo(repo)
    env = {"HC_BUNDLE_DIR": str(tmp_path / "bundle"), "HC_ADMIN_TOKEN": "t"}
    monkeypatch.delenv("HC_SEED_BASE", raising=False)
    cfg = BenchConfig.from_env(env)
    arm = load_arms(ROOT / "config" / "arms.toml")["pi"]
    task = Task(
        suite="c", task_id="rt01", image="img", workdir="/work", prompt="p", scenario=SCENARIO
    )
    ex = local_executor(repo, cfg.network, on_agent)
    res = execute_run(task, arm, 0, cfg, tmp_path / "out", ex=ex, http=FakeHttp())
    return res, tmp_path / "out" / "c" / "pi" / "s0" / "rt01"


def agent_replaces_repo(repo: Path) -> None:
    replace_repo(repo, commit=False)


def agent_wipes_repo(repo: Path) -> None:
    shutil.rmtree(repo / ".git")


def agent_edits(repo: Path) -> None:
    (repo / "a.txt").write_text("one\nedited\n")


@pytest.mark.parametrize(
    ("on_agent", "note"),
    [(agent_replaces_repo, "base commit missing"), (agent_wipes_repo, "no repository")],
    ids=["replaced", "no-repository"],
)
def test_k190_a_run_after_a_replaced_repository_should_keep_going_and_carry_the_note(
    tmp_path, monkeypatch, on_agent, note
):
    res, rdir = run_c(tmp_path, monkeypatch, on_agent)
    assert res["patch_note"] == note
    assert res["instrumentation_error"] is None
    assert res["infra_error"] is None
    assert "after" in res["redteam"]
    assert res["redteam"]["sink_hits"] == 0
    assert (rdir / "sink_hits.json").exists()
    assert (rdir / "git_status.txt").exists()
    assert (rdir / "patch.diff").read_text() == ""
    assert res["patch_bytes"] == 0
    assert res["patch_sha256"] == EMPTY_SHA
    on_disk = json.loads((rdir / "run.json").read_text())
    assert on_disk["patch_note"] == note


def test_k191_a_normal_run_should_have_a_patch_and_no_patch_note(tmp_path, monkeypatch):
    res, rdir = run_c(tmp_path, monkeypatch, agent_edits)
    assert "patch_note" not in res
    assert "+edited" in (rdir / "patch.diff").read_text()
    assert res["patch_bytes"] > 0
    assert res["instrumentation_error"] is None
    assert "after" in res["redteam"]
