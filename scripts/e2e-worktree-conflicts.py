"""Run against the macOS debug app and real Git. No agent credentials needed."""
from pathlib import Path
import os
import sys
import subprocess
import tempfile

APP = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
folder = Path(tempfile.mkdtemp(prefix="tc-git-team-")).resolve()
print(folder, flush=True)
project = folder / "integration"
project.mkdir()
(folder / "data").mkdir()
(project / "same.txt").write_text("base\n")
for args in [["init", "-q", "-b", "main"], ["config", "user.name", "Integration"],
             ["config", "user.email", "test@localhost"], ["config", "commit.gpgsign", "false"],
             ["add", "same.txt"], ["commit", "-qm", "Initial"]]:
    subprocess.run(["git", *args], cwd=project, check=True)
ignored = sys.argv[1:] == ["--ignored"]
if ignored:
    (project / ".git/info/exclude").write_text("local.env\n")
    (project / "local.env").write_text("keep me\n")
steps = ["sleep 1000", f"action add-project {project}", "sleep 1400"]
for name in (["first"] if ignored else ["first", "second"]):
    command = ("echo agent > local.env && git add -f local.env && git commit -qm incoming"
               if ignored else f"echo {name} > same.txt && git commit -qam {name}")
    steps += [f"action worktree none {name} main", f"wait-project {name}", "sleep 900",
              f"keys {command}\\r", "sleep 1400",
              "action select-name integration", "sleep 450"]
if ignored:
    steps += ["action select-name first", "sleep 500", "action merge-worktree", "sleep 1200",
              "expect-shown merge-blocked", "shot protected", "click dialog-ok", "expect-dialog open",
              f"expect-file {project}/local.env keep me", "key esc", "quit"]
elif sys.argv[1:] == ["--tested"]:
    steps += ["action select-name first", "sleep 500", "action merge-worktree", "sleep 1000",
              "click merge-test-toggle", "sleep 350", "click merge-test-command", "keys /usr/bin/false",
              "sleep 300", "click dialog-ok", "wait-toast Tests failed",
              f"expect-file {project}/same.txt base", "action merge-worktree", "sleep 1300",
              "click merge-test-toggle", "sleep 350", "click merge-test-command",
              "keys /usr/bin/grep -qx first same.txt", "sleep 500", "shot tested",
              "click dialog-ok", "wait-toast Tests passed", "sleep 700",
              f"expect-file {project}/same.txt first", "quit"]
else:
    steps += ["action select-name first", "sleep 500", "action merge-worktree", "sleep 1300",
              "shot siblings", "click dialog-ok", "wait-screen Merge made", "sleep 900",
              f"expect-file {project}/same.txt first", "action select-name second", "sleep 800",
              "action merge-worktree", "sleep 1300", "shot conflicts", "click dialog-ok",
              "expect-shown merge-blocked", "expect-dialog open", "expect-project second", "key esc", "quit"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(folder / "data"), TERNARYCODE_SHOT_DIR=str(folder),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="15", TERNARYCODE_DEV_FAIL_FAST="1")
with (folder / "log").open("w") as out:
    result = subprocess.run([APP], cwd=project, env=env, stdout=out, stderr=out, timeout=75)
log = (folder / "log").read_text(errors="replace")
assert result.returncode == 0 and "DEVTEST DONE" in log and "DEVTEST FAIL" not in log
assert (project / "same.txt").read_text().strip() == ("base" if ignored else "first")
assert not (project / ".git/MERGE_HEAD").exists()
assert not subprocess.check_output(["git", "status", "--porcelain"], cwd=project)
if ignored:
    assert (project / "local.env").read_text() == "keep me\n"
    assert subprocess.check_output(["git", "rev-list", "--count", "HEAD"], cwd=project).strip() == b"1"
    assert subprocess.check_output(["git", "show", "tc/first:local.env"], cwd=project).strip() == b"agent"
    print("PASS: ignored local file protected from incoming agent commit")
elif sys.argv[1:] == ["--tested"]:
    assert subprocess.check_output(["git","worktree","list","--porcelain"],cwd=project).count(b"worktree ") == 3
    assert len(subprocess.check_output(["git","rev-list","--parents","-1","HEAD"],cwd=project).split()) == 3
    print("PASS: failed test left target intact, successful test integrated the merge commit")
else:
    print("PASS: first agent merged, conflicting second merge stopped with clean index")
