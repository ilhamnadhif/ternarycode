"""macOS live E2E. Uses the real desktop, Git, hook socket and signed-in Codex."""
import signal
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "target/debug/ternarycode"
MODEL = "gpt-6-luna"


def call(name, **args):
    result = subprocess.run([os.environ["TERNARYCODE_HOOK"], "call", name, json.dumps(args)],
                            text=True, capture_output=True, timeout=40)
    if result.returncode:
        raise RuntimeError(f"{name}: {(result.stderr or result.stdout)[:350]}")
    return json.loads(result.stdout)


def disconnect(folder, cwd):
    """Terminate only the test app's Codex app-server in the disposable checkout."""
    app = int((folder / "pid-app").read_text())
    assert Path(cwd).resolve().parent == folder / "project.worktrees"
    children = subprocess.check_output(["pgrep", "-P", str(app)], text=True).split()
    matches = []
    for pid in children:
        exe = subprocess.run(["ps", "-p", pid, "-o", "comm="], capture_output=True, text=True).stdout.strip()
        if not exe or Path(exe).resolve() != Path(shutil.which("codex")).resolve():
            continue
        live = subprocess.run(["lsof", "-a", "-p", pid, "-d", "cwd", "-Fn"], capture_output=True, text=True)
        if "n" + cwd in live.stdout.splitlines():
            matches.append(int(pid))
    assert len(matches) == 1
    os.kill(matches[0], signal.SIGTERM)
    print("Terminated one isolated Codex app-server", flush=True)


def recovery(folder):
    key = secrets.token_hex(4)
    prompt = f"Only call agent_report state done with exactly {key}. Never touch files."
    tasks = [dict(title="Recover", retries=1, prompt=prompt),
             dict(title="Check budget", depends_on=[1], prompt=prompt, budget=dict(usd=0.000001, usd_per_million=1))]
    status = call("agent_spawn", provider="codex", model=MODEL, effort="low", tasks=tasks)
    interrupted = False
    deadline = time.monotonic() + 100
    last = None
    while time.monotonic() < deadline:
        status = call("agent_status", after=status["cursor"], wait_seconds=25)
        first, second = status["workers"]
        states = first["state"], second["state"]
        if last != states:
            print(states, first["job"]["attempt"], flush=True)
            last = states
        if not interrupted and first["state"] == "working":
            disconnect(folder, first["cwd"])
            interrupted = True
        if second["state"] == "budget":
            assert first["job"]["attempt"] == 2 and first["report"] == key and interrupted
            assert second["job"]["usd"] >= 0.000001 and not second["can_send"]
            call("agent_focus", id=second["id"])
            (folder / "passed").touch()
            return
    raise TimeoutError("No verified recovery")


def placement(folder, git, args):
    project = folder / "project"
    key = (folder / "code").read_text()
    (project / "local.txt").write_text(key)
    tasks = [dict(title="Audit", prompt="Audit the current folder. Read local.txt and report its exact content via agent_report state done. Do not edit files.")]
    for name in ("catalog", "cart"):
        tasks.append(dict(title=name, sandbox="workspace", verify=dict(files=[name + ".txt"], changes=git),
                          prompt=f"Use apply_patch to create {name}.txt with only {name}. Call agent_report state done with just {name}."))
    if git:
        # Exercise automatic isolation even without verify.changes or an explicit sandbox.
        tasks[2].pop("sandbox")
        tasks[2]["verify"].pop("changes")
        subprocess.run(["git", "switch", "-q", "--detach"], cwd=project, check=True)
        try:
            audit = call("agent_spawn", **args, tasks=tasks[:1], preview=True)
            assert audit["tasks"][0]["workspace"]["isolation"] == "shared"
            try:
                call("agent_spawn", **args, tasks=tasks, preview=True)
            except RuntimeError as error:
                assert "local branch" in str(error), error
            else:
                raise AssertionError("A detached HEAD cannot provide a local merge target")
        finally:
            subprocess.run(["git", "switch", "-q", "main"], cwd=project, check=True)
    plan = call("agent_spawn", **args, tasks=tasks, preview=True)
    assert not plan["created"] and not (folder / "project.worktrees").exists()
    expected = ["shared"] + ["worktree" if git else "shared"] * 2
    assert [r["workspace"]["isolation"] for r in plan["tasks"]] == expected
    if git:
        assert [r["workspace"]["reason"] for r in plan["tasks"]] == ["read_only", "required", "write_capable"]
    status = call("agent_spawn", **args, tasks=tasks)
    workers = status["workers"]
    assert [w["isolation"] for w in workers] == expected and workers[0]["sandbox"] == "read_only"
    assert all(w["shared_without_git"] == (not git) for w in workers)
    assert Path(workers[0]["cwd"]) == project
    for w in workers[1:]:
        path = Path(w["cwd"])
        if git:
            assert path != project and not (path / "local.txt").exists()
            assert w["worktree"]["base"] == "main" and w["worktree"]["start"] == subprocess.check_output(
                ["git","rev-parse","HEAD"], text=True, cwd=path).strip()
            assert w["worktree"]["branch"] == subprocess.check_output(["git","branch","--show-current"],text=True,cwd=path).strip()
        else:
            assert not w["worktree"] and path == project
    deadline = time.monotonic() + 105
    while time.monotonic() < deadline:
        status = call("agent_status", after=status["cursor"], wait_seconds=25)
        workers = status["workers"]
        states = [w["state"] for w in workers]
        print(states, flush=True)
        assert not set(states).intersection({"rate_limited", "failed", "blocked", "unreported"})
        if not git and states[1] != "done":
            assert states[2] == "queued"
        if states == ["done"] * 3:
            assert all(token in w["report"] for w, token in zip(workers, (key, "catalog", "cart")))
            assert all(w["observed_model"] == MODEL and not w["model_mismatch"] for w in workers)
            for w, name in zip(workers[1:], ("catalog", "cart")):
                path = Path(w["cwd"])
                assert (path / (name + ".txt")).read_text().strip() == name
                if git:
                    assert not (project / (name + ".txt")).exists()
                    assert not (path / ("cart.txt" if name == "catalog" else "catalog.txt")).exists()
            assert (project / ".git").exists() == git
            (folder / "passed").touch()
            return
    raise TimeoutError("Workspace placement")


def scenario(folder, name):
    code = (folder / "code").read_text()
    args = dict(provider="codex", model=MODEL, effort="low")
    if name in ("mixed", "no-git"):
        return placement(folder, name == "mixed", args)
    prompt = f"Call agent_report with state done and message exactly {code}. Do not touch any files."
    first = dict(title="Source", prompt=prompt, verify=dict(report_contains=code), sandbox="read_only")
    if name == "cleanup":
        first.update(sandbox="workspace", prompt=f"Create note.txt containing exactly {code} using apply_patch then call agent_report state done with only {code}.",
                     verify=dict(changes=True, files=["note.txt"]))
    if name == "gates":
        first.update(sandbox="workspace", verify=dict(files=["missing.txt"], changes=True, report_contains=code))
    if name == "crash":
        first.update(resume=True, retries=1)
    jobs = [first]
    if name == "analytics":
        jobs.append(dict(title="Check", sandbox="read_only", depends_on=[1],
                         prompt="Read the first task report from this message and call agent_report state done with the same code."))
    if name == "daily":
        jobs.append(dict(title="Held", prompt=prompt))
    result = call("agent_spawn", **args, tasks=jobs)
    source = result["workers"][0]
    if name == "crash":
        (folder / "submitted").touch()
        return
    if name == "gates":
        discover()
        result = call("agent_spawn", **args, tasks=[dict(title="Wait", after=[source["id"]], prompt=prompt)])
        assert result["workers"][1]["job"]["depends_on"] == [source["id"]]
    corrected = False
    deadline = time.monotonic() + 110
    while time.monotonic() < deadline:
        result = call("agent_status", after=result["cursor"], wait_seconds=25)
        workers = result["workers"]
        source = workers[0]
        print([w["state"] for w in workers], flush=True)
        for worker in workers:
            if worker["state"] in ("rate_limited", "failed"):
                raise RuntimeError(f"Codex {MODEL}: worker {worker['id']} {worker['state']}")
        if name == "analytics" and all(w["state"] == "done" for w in workers):
            assert len(workers) == 2 and all(w["report"] == code for w in workers)
            (folder / "passed").touch()
            return
        if name == "gates":
            if source["state"] == "blocked" and not corrected:
                assert "missing.txt" in source["job"]["issue"] and workers[1]["state"] == "queued"
                assert not workers[1]["job"]["tokens"]
                assert not (Path(source["cwd"]) / "missing.txt").exists()
                assert "Source · Done" not in (folder / "log").read_text(errors="replace")
                call("agent_send", id=source["id"], prompt=(
                    f"New task. Create missing.txt with only {code} using apply_patch in this working directory. "
                    f"Then call agent_report with state done and message exactly {code}."))
                corrected = True
            if workers[1]["state"] == "done":
                assert corrected and source["state"] == "done" and not source["job"]["issue"]
                assert (Path(source["cwd"]) / "missing.txt").read_text().strip() == code
                assert not (Path(workers[1]["cwd"]) / "missing.txt").exists()
                assert source["report"] == workers[1]["report"] == code
                break
        if name == "daily":
            assert workers[1]["state"] in ("queued","paused")
            if workers[1]["state"] == "paused":
                assert result["usage"]["tokens"] > 0 and not workers[1]["job"]["tokens"]
                break
        if name == "cleanup" and source["state"] == "done":
            directory = Path(source["cwd"])
            assert (directory / "note.txt").read_text().strip() == code
            subprocess.run(["git","add","note.txt"],cwd=directory,check=True)
            subprocess.run(["git","commit","-qm","Agent note"],cwd=directory,check=True)
            (folder / "checkout").write_text(str(directory))
            call("agent_focus",id=source["id"])
            break
    else:
        raise TimeoutError(name)
    (folder / "passed").touch()


def crash_restart(folder, project, env):
    workspace = folder / "data/workspace.json"

    def job():
        if not workspace.exists():
            return {}
        return next((a["worker_job"] for p in json.loads(workspace.read_text())["projects"]
                     for a in p["panes"] if a.get("worker_job")), {})

    with (folder / "log").open("w") as out, subprocess.Popen([APP], cwd=project, env=env, stdout=out, stderr=out) as app:
        try:
            deadline = time.monotonic() + 60
            while app.poll() is None and time.monotonic() < deadline:
                time.sleep(.04)
                if job().get("state") == "working" and (folder / "submitted").exists():
                    time.sleep(.25)
                    assert job()["resume"] and job()["retries"] == 0
                    app.kill()
                    app.wait(timeout=8)
                    print("Stopped disposable desktop during real assignment", flush=True)
                    break
            else:
                raise TimeoutError("No dispatch checkpoint")
        finally:
            if app.poll() is None:
                app.kill()
    env["TERNARYCODE_DEV_SCRIPT"] = ";; ".join(["sleep 1400", "click session-pane:2",
            f"wait-file {folder}/recovered", "sleep 1000", "shot recovered", "quit"])
    with (folder / "restart").open("w") as out, subprocess.Popen([APP], cwd=project, env=env, stdout=out, stderr=out) as app:
        try:
            deadline = time.monotonic()+85
            states = []
            while app.poll() is None and time.monotonic() < deadline:
                time.sleep(.3)
                current = job()
                state = current.get("state")
                if not states or state != states[-1]:
                    states.append(state)
                    print(state, current.get("retries"),flush=True)
                if state == "done":
                    assert current["retries"] == 1 and current["report"] == (folder / "code").read_text()
                    (folder / "recovered").touch()
                    break
            else:
                raise TimeoutError("No verified result after restart")
            app.wait(timeout=20)
        finally:
            if app.poll() is None:
                app.kill()
    assert "DEVTEST DONE" in (folder / "restart").read_text()
    print("PASS: crash recovery and verified restart")


def discover():
    row, = call("agent_providers", provider="codex")["providers"]
    assert row["native_chat"] and row["installed"] and row["worker_full_access_requested"] is False
    data = call("agent_models", provider="codex", profile=row["selected_profile"], query=MODEL)
    model = next(x for x in data["models"] if x["id"] == MODEL)
    assert "low" in model["efforts"] and model["tool_calls"] is True
    assert data["environment"]["mcp_configured"] and "inherit" in row["permission_policy"]
    assert "--sandbox" in data["cli"]["flags"] and data["cli"]["commands"]
    assert "agent_report" in data["worker_tools"]
    return data


def parent(folder):
    project = folder / "project"
    assert Path.cwd().resolve() == project
    data = discover()
    if (folder / "scenario").exists():
        return scenario(folder, (folder / "scenario").read_text())
    if (folder / "recover").exists():
        return recovery(folder)
    code = secrets.token_hex(5)
    tasks = [dict(title="Write note", sandbox="workspace", route="simple", budget=dict(usd=1, usd_per_million=1),
                  prompt=f"Create result.txt containing just {code} using apply_patch in this working directory. "
                         f"Call agent_report state done with exactly {code}. No other actions."),
             dict(title="Review note", isolation="worktree", sandbox="read_only", route="simple", depends_on=[1],
                  prompt="Read the predecessor result from this message. Only call agent_report state done with the exact result as your message. Do not use other tools.")]
    assert next(m["id"] for m in data["models"] if "luna" in m["id"]) == MODEL
    tasks[0]["verify"] = dict(files=["result.txt"], changes=True, report_contains=code)
    plan = call("agent_spawn", provider="codex", template="investigate", input="notes", preview=True)
    assert plan["created"] == [] and plan["tasks"][1]["depends_on"] == [1]
    preview = call("agent_spawn", provider="codex", preview=True, tasks=[dict(title="Count",prompt="Count lines",route="auto",expected_tokens=25000,budget=dict(usd_per_million=2))])
    assert preview["tasks"][0]["estimated_usd"] == 0.05 and preview["tasks"][0]["route"] == "simple"
    batch = call("agent_spawn", provider="codex", tasks=tasks)
    assert all(w["model"] == MODEL and w["effort"] == "low" for w in batch["workers"])
    workers = batch["workers"]
    call("agent_queue", id=workers[1]["id"], action="pause")
    call("agent_focus", id=workers[1]["id"])
    dirs = [Path(w["cwd"]).resolve() for w in workers]
    assert len(set(dirs + [project])) == 3
    assert all((d / ".git").is_file() and (d / "base.txt").is_file() for d in dirs)
    assert len({w["project"] for w in workers}) == 2
    print("Two separate Git worktrees", batch["created"], flush=True)
    cursor = batch["cursor"]
    last = []
    deadline = time.monotonic() + 125
    while time.monotonic() < deadline:
        status = call("agent_status", after=cursor, wait_seconds=25)
        cursor = status["cursor"]
        first, second = status["workers"]
        states = [(w["state"], w["observed_model"], w["error"]) for w in (first, second)]
        if states != last:
            print(states, flush=True)
            last = states
        assert all(not w["model_mismatch"] and w["state"] not in ("failed", "rate_limited", "blocked") for w in (first, second))
        if first["state"] != "done":
            assert second["state"] in ("queued", "paused")
        if first["state"] == "done" and first["can_send"] and second["state"] == "paused":
            assert first["report"] == code and (dirs[0] / "result.txt").read_text().strip() == code
            assert not any((d / "result.txt").exists() for d in [dirs[1], project])
            assert first["job"]["tokens"] and first["job"]["usd"]
            (folder / "passed").touch()
            return
    raise TimeoutError("No verified worker result")


def run(recover=False, case=None):
    folder = Path(tempfile.mkdtemp(prefix="tc-live-team-")).resolve()
    print(folder, flush=True)
    data, project = folder / "data", folder / "project"
    data.mkdir()
    project.mkdir()
    (project / "base.txt").write_text("base\n")
    for args in [["init", "-q", "-b", "main"], ["add", "base.txt"],
                 ["-c", "user.name=E2E", "-c", "user.email=test@localhost", "commit", "-qm", "Base"]]:
        if case != "no-git":
            subprocess.run(["git", *args], cwd=project, check=True)
    settings = dict(skip_permissions=[], browser_agents=True, failover=dict(mode="manual"),
                    profiles=[dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)],
                    presets=[dict(id="codex", name="Codex", agent="codex", command=shutil.which("codex"))])
    if case:
        (folder / "scenario").write_text(case)
        (folder / "code").write_text(secrets.token_hex(6))
        settings["delegation"] = dict(recover=True, parallel=3 if case in ("mixed","no-git") else 1, daily_usd=0.000001 if case == "daily" else 0, usd_per_million=1)
    if profile := os.environ.get("TC_LIVE_CODEX_PROFILE"):
        import runpy
        config = runpy.run_path(str(ROOT / "scripts/e2e-native-live.py"))["settings"]([profile])
        assert config["profiles"][0]["agent"] == "codex"
        settings.update(profiles=config["profiles"], presets=config["presets"])
    (data / "settings.json").write_text(json.dumps(settings))
    command = shlex.join([sys.executable, str(Path(__file__).resolve()), str(folder)])
    steps = ["sleep 1300", f"action add-project-shell {project}", "sleep 1600",
             f"pane-input {command} > {folder}/result 2>&1\\r", f"wait-file {folder}/finished",
             "sleep 1500", "shot workers"]
    if case == "mixed":
        steps[-1:] = ["expect-shown session-pane:3", "expect-shown worker-row:5", "expect-shown worker-row:7", "shot workers"]
    if case == "cleanup":
        steps += ["action merge-worktree", "sleep 1400", "click merge-test-toggle", "sleep 400",
                  "click merge-test-command", "keys /bin/test -s note.txt", "click merge-test-cleanup",
                  "sleep 500", "shot cleanup", "click dialog-ok", "wait-toast Tests passed", "sleep 1800", "quit"]
    elif case == "crash":
        steps = steps[:4] + ["sleep 85000", "quit"]
    elif case == "analytics":
        steps += ["action settings", "sleep 500", "click settings:Analytics", "wait-shown analytics-summary",
                  "sleep 700", "shot analytics", "key esc", "sleep 400", "restart-in-place", "sleep 2500",
                  "action settings", "sleep 500", "click settings:Analytics", "wait-shown analytics-summary", "quit"]
    elif case == "gates":
        steps += ["expect-shown worker-row:4", "expect-shown worker-row:6", "right-click worker-row:4",
                  "sleep 500", "shot worker-menu", "key esc", "quit"]
    elif case:
        steps.append("quit")
    elif recover:
        (folder / "recover").touch()
        steps.append("quit")
    else:
        steps = steps[:4] + ["wait-shown worker-read-only:6", "expect-hidden worker-control:6",
                             f"wait-file {folder}/finished", "sleep 1200", "shot paused", "quit"]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
    env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(folder),
               TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="155", TERNARYCODE_DEV_FAIL_FAST="1")
    if case == "crash":
        return crash_restart(folder, project, env)
    with (folder / "log").open("w") as out:
        with subprocess.Popen([APP], cwd=project, env=env, stdout=out, stderr=out) as result:
            (folder / "pid-app").write_text(str(result.pid))
            try:
                result.wait(timeout=200)
            finally:
                if result.poll() is None:
                    result.kill()
    print((folder / "result").read_text())
    assert result.returncode == 0 and "DEVTEST DONE" in (folder / "log").read_text(errors="replace")
    assert (folder / "passed").exists()
    projects = json.loads((data / "workspace.json").read_text())["projects"]
    if case:
        if case == "gates":
            notifications = [line for line in (folder / "log").read_text(errors="replace").splitlines()
                             if "DEVTEST LOG: notify" in line and "Source ·" in line]
            assert len([line for line in notifications if "Source · Done" in line]) == 1, notifications
            assert "missing.txt" in notifications[0], notifications
        if case == "analytics":
            ws = json.loads((data / "workspace.json").read_text())
            rows = [r for day in ws["worker_history"].values() for r in day.values()]
            assert sum(r["passed"] for r in rows) == 2 and sum(r["tokens"] for r in rows) > 0, rows
        if case == "cleanup":
            assert not Path((folder / "checkout").read_text()).exists()
            assert (project / "note.txt").read_text().strip() == (folder / "code").read_text()
            assert len(projects) == 1
        print("PASS", case)
        return
    children = [p for p in projects if p.get("parent")]
    assert len(children) == 2 and all(p["panes"][0]["worker"]["parent"] == 2 for p in children)
    if recover:
        alerts = [line for line in (folder / "log").read_text(errors="replace").splitlines()
                  if "DEVTEST LOG: notify" in line and "Recover ·" in line]
        assert len(alerts) == 1 and "Recover · Done" in alerts[0], alerts
        assert {p["panes"][0]["worker_job"]["state"] for p in children} == {"done", "budget"}
        ws = json.loads((data / "workspace.json").read_text())
        rows = [r for day in ws["worker_history"].values() for r in day.values()]
        assert sum(r["passed"] for r in rows) == sum(r["failed"] for r in rows) == 1, rows
        print("PASS: automatic reconnect, one retry, budget enforcement and one outcome per assignment")
        return
    jobs = {p["panes"][0]["id"]:p["panes"][0]["worker_job"] for p in children}
    assert jobs[4]["state"] == "done" and jobs[6]["state"] == "paused" and jobs[6]["pending"]
    env["TERNARYCODE_DEV_SCRIPT"] = ";; ".join([
        "sleep 1400", "click session-pane:2", "sleep 1100",
        f"pane-input {shlex.join([sys.executable, str(Path(__file__).resolve()), '--resume-queued'])}\r",
        "sleep 800", "click session-pane:6", "wait-shown worker-read-only:6", "shot resumed",
        f"wait-file {folder}/reported", "sleep 1300", "shot workers",
        "expect-hidden worker-control:6", "expect-hidden chat-composer", "click worker-parent:6", "sleep 500", "quit"])
    env["TERNARYCODE_DEV_WAIT"] = "35"
    with (folder / "restart").open("w") as out, subprocess.Popen([APP], cwd=project, env=env, stdout=out, stderr=out) as app:
        try:
            deadline = time.monotonic() + 65
            while app.poll() is None and time.monotonic() < deadline:
                time.sleep(.4)
                saved = json.loads((data / "workspace.json").read_text())
                current = {a["id"]:a["worker_job"] for p in saved["projects"] for a in p["panes"] if a.get("worker_job")}
                if current.get(6,{}).get("state") == "done":
                    assert current[6]["report"] == jobs[4]["report"] and current[6]["dependencies"] == [4]
                    assert current[4]["report"] == jobs[4]["report"]
                    (folder / "reported").touch()
                    break
            app.wait(timeout=20)
        finally:
            if app.poll() is None:
                app.kill()
    assert (folder / "reported").exists() and "DEVTEST DONE" in (folder / "restart").read_text(errors="replace")
    print("PASS: worktrees, real edit, paused dependency, restart, report, parent control and workspace")


if __name__ == "__main__":
    if sys.argv[1:] == ["--resume-queued"]:
        call("agent_queue", id=6, action="resume")
    elif sys.argv[1:] == ["--recover"]:
        run(recover=True)
    elif len(sys.argv) == 2 and sys.argv[1] in ("--crash","--gates","--daily","--cleanup","--analytics","--mixed","--no-git"):
        run(case=sys.argv[1][2:])
    elif len(sys.argv) == 2 and Path(sys.argv[1]).is_dir():
        directory = Path(sys.argv[1])
        try:
            parent(directory)
        finally:
            (directory / "finished").touch()
    elif len(sys.argv) == 1:
        run()
    else:
        raise SystemExit("usage: e2e-live-orchestration.py [--recover|--crash|--gates|--daily|--cleanup|--analytics|--mixed|--no-git]")
