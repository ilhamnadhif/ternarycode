"""macOS desktop, real PTYs. Use --minutes 120 for a two-hour soak."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--minutes", type=int, default=0)
parser.add_argument("--binary", type=Path, default=Path(__file__).resolve().parents[1] / "target/debug/ternarycode")
args = parser.parse_args()
if not 0 <= args.minutes <= 720:
    parser.error("choose a duration between 0 and 720 minutes")
work = Path(tempfile.mkdtemp(prefix="tc-load-")).resolve()
print(work, flush=True)
data, project = work / "data", work / "project"
data.mkdir()
project.mkdir()
(data / "settings.json").write_text(json.dumps(dict(check_updates=False, window=[60, 40, 1280, 800])))
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
steps = ["log first-frame", "sleep 900", f"action add-project-shell {project}", "sleep 900"]
for n in range(1, 51):
    if n > 1:
        steps += ["action new-tab", "sleep 300"]
    steps += [f"pane-input /usr/bin/seq 1 3000 && echo $$ > pid-{n}\\r", f"wait-file {project}/pid-{n}"]
    if n in (10, 25, 50):
        steps += [f"expect-tab-count {n}", f"expect-alive {n}", "sleep 1800", f"log-mem tabs-{n}",
                  f"frames 60 tabs-{n}", "sleep 1400", f"log start-{n}", "sleep 6000", f"log end-{n}"]
# Check continuity of both the workspace and the live process across a real exec.
steps += ["restart-in-place", "sleep 2800", "expect-tab-count 50", "expect-alive 50",
          "pane-input echo $$ > resumed\\r", f"wait-file {project}/resumed", "log-mem resumed"]
for i in range(args.minutes):
    steps += ["sleep 60000", "expect-alive 50", f"log-mem minute-{i+1}"]
steps += ["expect-tab-count 50", "pane-input echo $$ > final-pid\\r", f"wait-file {project}/final-pid", "quit"]
assert all(step.endswith("\\r") for step in steps if step.startswith("pane-input "))
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_DEV_SCRIPT=";; ".join(steps),
           TERNARYCODE_DEV_WAIT="18", TERNARYCODE_DEV_FAIL_FAST="1", TERNARYCODE_SHOT_DIR=str(work))
start = time.monotonic()
with (work / "log").open("w") as log, subprocess.Popen([args.binary.resolve()], cwd=project, env=env, stdout=log, stderr=log) as app:
    samples = {}
    with (work / "log").open() as stream:
        while app.poll() is None:
            if time.monotonic() - start > 220 + args.minutes * 65:
                app.terminate()
                raise TimeoutError(work)
            for line in stream:
                if "DEVTEST LOG: first-frame" in line:
                    print(f"First UI script step within {time.monotonic()-start:.2f}s", flush=True)
                if "DEVTEST MEM" in line or "DEVTEST FRAMES" in line:
                    print(line.strip(), flush=True)
                mark = re.search(r"DEVTEST LOG: (start|end)-(\d+)", line)
                if not mark:
                    continue
                raw = subprocess.run(["ps", "-o", "time=", "-p", str(app.pid)], capture_output=True, text=True).stdout
                cpu = sum(float(t) * 60**i for i,t in enumerate(reversed(raw.strip().split(":"))))
                now = time.monotonic()
                kind, count = mark.groups()
                if kind == "start":
                    samples[count] = (now, cpu)
                else:
                    wall, used = samples[count]
                    print(f"{count} tabs, idle CPU {(cpu-used)*100/(now-wall):.2f}% (app only)", flush=True)
            time.sleep(0.1)
log = (work / "log").read_text()
assert app.returncode == 0 and "DEVTEST DONE" in log and "DEVTEST FAIL" not in log
assert log.count("DEVTEST MEM minute-") == args.minutes
assert len({(project / f"pid-{i}").read_text() for i in range(1, 51)}) == 50
assert (project / "pid-50").read_text() == (project / "resumed").read_text() == (project / "final-pid").read_text()
print("PASS: 50 real terminals, scrollback and live restart", flush=True)
