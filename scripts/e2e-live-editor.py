"""macOS PTY, viewer, rust-analyzer and Dart SDK integration through native input.

Run after cargo build. Leaves evidence under target/ and never binds a fake LSP.
"""

import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def reader(mode):
    return ["wait-shown editor-tools", "mouse move editor-tools", "sleep 150", "mouse down editor-tools",
            "sleep 80", "mouse up editor-tools", f"wait-shown reader:{mode}", f"click reader:{mode}"]


def command_click(target):
    return [f"mouse cmd-{event} {target}" for event in ("move", "down", "up")]


def main():
    if sys.platform != "darwin" or any(key in os.environ for key in ("TERNARYCODE_LSP_OVERRIDE", "TERNARYCODE_AGENT_HOME")):
        raise SystemExit("Requires macOS with real language servers, without CLI or LSP overrides")
    binary = ROOT / "target/debug/ternarycode"
    if not binary.exists():
        raise SystemExit("Run cargo build first")
    folder = Path(tempfile.mkdtemp(prefix="live-editor.", dir=ROOT / "target"))
    print("Evidence:", folder, flush=True)
    p = folder / "workspace"
    for name in ("src", "lib", "bin"):
        (p / name).mkdir(parents=True)
    for name in ("data", "keyring", "shots"):
        (folder / name).mkdir()
    subprocess.run(["git", "init", "-q"], cwd=p, check=True)
    (p / "Cargo.toml").write_text('[package]\nname="prices"\nversion="0.1.0"\nedition="2024"\n[workspace]\n')
    (p / "src/lib.rs").write_text("pub fn add(a: u64, b: u64) -> u64 {\n    a + b\n}\n\npub mod totals;\n")
    (p / "src/totals.rs").write_text("pub fn total(price: u64) -> u64 {\n    crate::add(price, 2)\n}\n\n"
                                      "pub fn subtotal(price: u64) -> u64 {\n    crate::add(price, 1)\n}\n\npub fn invoice() -> u64 { total(5) }\n")
    (p / "pubspec.yaml").write_text("name: prices\nenvironment:\n  sdk: ^3.9.0\n")
    (p / "lib/prices.dart").write_text("int orderTotal(int price, int tax) => price + tax;\n")
    (p / "lib/failure.dart").write_text("void rejectPrice() {\n  throw Exception('Invalid price');\n}\n")
    (p / "bin/fail.dart").write_text("import 'package:prices/failure.dart';\nvoid main() => rejectPrice();\n")
    (p / "lib/main.dart").write_text("import 'prices.dart';\n\nvoid main() {\n  print(orderTotal(70, 30));\n"
                                      "  print(orderTotal(35, 15));\n}\n")
    subprocess.run(["git", "add", "src", "lib"], cwd=p, check=True)
    subprocess.run(["git", "-c", "user.name=Editor Test", "-c", "user.email=editor@example.invalid",
                    "-c", "core.hooksPath=/dev/null", "commit", "-qm", "Initial prices", "--no-gpg-sign"], cwd=p, check=True)
    subprocess.run(["cargo", "check", "--offline"], cwd=p, check=True)
    subprocess.run(["dart", "pub", "get", "--offline"], cwd=p, check=True)
    assert subprocess.check_output(["dart", "run", "lib/main.dart"], cwd=p, text=True).splitlines() == ["100", "50"]
    failure = subprocess.run(["dart", "run", "bin/fail.dart"], cwd=p, text=True, capture_output=True)
    trace = re.search(r"package:prices/failure\.dart:(\d+):(\d+)", failure.stderr)
    assert failure.returncode != 0 and trace, failure.stderr
    shutil.copy(ROOT / "docs/screenshots/focus.png", p / "hero banner.png")
    shutil.copy(ROOT / "docs/screenshots/changes.png", p / "changes.png")
    (p / "report.md").write_text("# Price review\n\n- Tea: 100\n- Coffee: 50\n\n```\norderTotal(70, 30)\n```\n")
    (p / "prices.json").write_text(json.dumps({"prices": [100, 50], "currency": "USD"}))
    (p / "report.ipynb").write_text(json.dumps({"nbformat": 4, "nbformat_minor": 4, "metadata": {"language_info": {"name": "python"}}, "cells": [
        {"cell_type": "markdown", "metadata": {}, "source": ["# Pricing"]},
        {"cell_type": "code", "metadata": {}, "execution_count": 3, "source": ["print(70 + 30)"],
         "outputs": [{"output_type": "stream", "name": "stdout", "text": ["100"]}]}
    ]}))
    (p / "usage.txt").write_text("orderFee = 10\norderFee(1)\norderFees = 99\n")
    go_steps = []
    if shutil.which("gopls") or (Path.home() / "go/bin/gopls").is_file():
        (p / "go.mod").write_text("module example.test/routes\n\ngo 1.22\n")
        (p / "routes.go").write_text("package routes\n\nfunc Route(ctx string) string { return ctx }\n")
        (p / "server.go").write_text('package routes\n\nfunc service() string { return Route("one") }\n'
                                     'func server() string { return Route("two") }\n')
        (p / "main.go").write_text("package routes\n\nfunc Show() {\nPrint()\n}\n")
        (p / "print.go").write_text("package routes\n\nfunc Print() {}\n")
        # Start with no outline. Then follow a usage back to the declaration.
        go_steps = [
            f"goto {p}/routes.go 2 7", "wait-active routes.go", "wait-caret 3", "sleep 400",
            *command_click("editor-caret"), "wait-lsp ready", "wait-shown peek-usage:3", "wait-shown peek-usage:4",
            "sleep 350", "shot go-references", "keys two", "wait-hidden peek-usage:3", "wait-shown peek-usage:4",
            "key enter", "wait-active server.go", "wait-caret 4",
            "wait-column 31", "sleep 400", *command_click("editor-caret"),
            "wait-active routes.go", "wait-caret 3", "wait-column 6",
            # Following a link keeps the original preview, even after previewing another file.
            "action files", "wait-tree main.go", "click tree:main.go", "wait-open main.go preview",
            "sleep 300", "click editor-text", "key cmd+up", "key down", "key down", "key down",
            "key right", "key right", "wait-caret 4", "wait-column 3", "wait-open main.go preview",
            *command_click("editor-caret"), "wait-open print.go pinned", "wait-caret 3", "sleep 350", "shot go-pinned",
            "click tree:go.mod", "wait-open go.mod preview", "click tree:main.go", "wait-open main.go pinned",
            "action files",
        ]
    (p / "price.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">'
                                 '<circle cx="50" cy="50" r="45" fill="#328779"/></svg>')
    with sqlite3.connect(p / "prices.sqlite") as db:
        db.executescript("CREATE TABLE prices(name, total); INSERT INTO prices VALUES ('Tea', 100), ('Coffee', 50);")
    steps = [
        "sleep 900", f"action add-project-shell {p}", "sleep 1300",
        r"keys clear; for i in 1 2 3 4 5 6 7 8; do echo '[Preview](hero banner.png)'; done\r",
        "wait-screen Preview", "sleep 300", "mouse move pane:2@0.055,0.06", "sleep 1200", "shot hover",
        "mouse cmd-move pane:2@0.055,0.06", "mouse cmd-down pane:2@0.055,0.06", "mouse cmd-up pane:2@0.055,0.06",
        "wait-doc kind=image state=ready", "wait-active hero banner.png", "sleep 400", "shot opened",
        "click gallery-strip", "wait-shown gallery-item:0", "wait-shown gallery-item:1",
        "wait-shown gallery-before", "click gallery-before", "click gallery-next", "wait-active changes.png",
        "wait-doc kind=image state=ready", "click gallery-compare", "wait-shown gallery-divider", "sleep 400", "shot compare",
        "focus-pane 0", "sleep 400", r"keys clear; dart run bin/fail.dart\r", "wait-screen Invalid price",
        "wait-status idle", "shot stack",
        f"goto {p}/lib/failure.dart {int(trace[1]) - 1} {int(trace[2]) - 1}",
        "wait-active failure.dart", f"wait-caret {trace[1]}", f"wait-column {trace[2]}", "shot error-location",
        *go_steps,
        f"goto {p}/src/lib.rs 0 8", "sleep 300", "action ide refs", "wait-lsp ready", "wait-shown lens-count:0:2",
        "double-click function:0", "wait-shown peek-usage:2", "wait-shown peek-usage:6", "sleep 300", "shot rust-peek-refs",
        "click peek-usage:2", "wait-active totals.rs", "wait-caret 2", "wait-hidden peek-usage:2",
        "sleep 350", *command_click("editor-caret"), "wait-active lib.rs", "wait-shown function:0",
        "sleep 350", *command_click("function:0"), "wait-shown peek-usage:2", "wait-shown peek-usage:6",
        "key esc", "wait-hidden peek-usage:2", "sleep 300",
        *command_click("function:0"), "wait-shown peek-usage:2", "sleep 300", "key down", "key shift+enter",
        "wait-active totals.rs", "wait-caret 6", "wait-shown side-line:1", "action ide split",
        f"goto {p}/src/lib.rs 0 8", "wait-shown lens:0", "sleep 300",
        "click lens:0", "wait-locations 2", "wait-shown usage:2", "sleep 400", "shot rust-refs",
        "click usage:2", "wait-active totals.rs", "wait-caret 2", "action ide split", "wait-shown side-line:1",
        "sleep 300", "shot split", "click side-text", "wait-active lib.rs",
        "key cmd+a", "keys // split edit", "wait-editor // split edit",
        *reader("Blame"), "wait-shown blame-line:0", "click reader-close",
        "click editor-text", "key cmd+z", "wait-editor pub fn add",
        "click side-text", "wait-active totals.rs", "wait-editor pub fn total", f"goto {p}/src/totals.rs 1 12", "sleep 300", "action ide peek",
        "wait-shown peek-definition", "shot peek", "click peek-definition", "wait-active lib.rs", "wait-caret 1",
        "action ide split", "sleep 300", "action ide incoming", "wait-locations 2", "wait-shown usage:5", "click call-expand:total",
        "wait-shown call-expand:invoice", "shot incoming", "action ide impact", "wait-shown impact-results", "shot impact", "key esc", "sleep 300",
        *reader("Fold"), "wait-shown reader-fold:0",
        "wait-shown reader-row:1", "click reader-fold:0", "wait-hidden reader-row:1", "expect-shown reader-row:0",
        "shot fold", "click reader-close",
        *reader("Outline"), "wait-shown reader-row:0", "shot outline", "click reader-close",
        *reader("Blame"), "wait-shown blame-line:0", "shot blame", "click reader-close",
        f"goto {p}/src/totals.rs 0 8", "sleep 300", "action ide outgoing", "wait-locations 1", "wait-shown usage:1", "shot outgoing",
        f"goto {p}/lib/prices.dart 0 6", "sleep 300", "action ide refs", "wait-lsp ready", "wait-shown lens-count:0:2",
        "click lens:0", "wait-locations 2", "wait-shown usage:5", "sleep 400", "shot dart-refs", "click usage:5",
        "wait-active main.dart", "wait-caret 5", "sleep 300", "shot dart-goto",
        f"goto {p}/usage.txt 0 4", "sleep 300", "action ide refs", "wait-locations 2", "wait-shown usage:1",
        "sleep 400", "shot fallback", "click panel-toggle:Files", "click panel-toggle:Files",
        f"goto {p}/usage.txt 0 4", "sleep 300", "key alt+shift+l", "sleep 200", "keys newFee",
        r"wait-editor newFee = 10\nnewFee(1)\norderFees = 99", "shot multi", "key esc", "action save",
        f"expect-file {p}/usage.txt newFee(1)", *reader("History"),
        "wait-shown restore-snapshot", "click restore-snapshot", "wait-editor orderFee(1)", f"expect-file {p}/usage.txt newFee(1)",
    ]
    for file in ("report.md", "prices.json"):
        steps.extend([f"open-file {p}/{file}", f"wait-active {file}", "wait-shown editor-preview", "click editor-preview",
                      "wait-shown reader-row:2", "sleep 300", f"shot {file.split('.')[1]}", "click reader-close"])
    steps.extend([f"open-file {p}/report.ipynb", "wait-active report.ipynb", "wait-shown reader-row:2",
                  "shot ipynb", "click notebook-section:0", "wait-hidden reader-row:1", "click notebook-section:0",
                  "wait-shown reader-row:2", "click notebook-output:1", "wait-hidden reader-row:2", "click notebook-output:1",
                  "wait-shown reader-row:2", "mouse move reader-row:1", "wait-shown notebook-copy:1",
                  "expect-hidden reader-close", "expect-hidden editor-preview",
                  "click notebook-cell:1", "wait-shown notebook-editor:1", "key cmd+a", "keys print(75 + 30)",
                  "wait-editor print(75 + 30)", "shot notebook-edit", "key esc", "wait-hidden notebook-editor:1",
                  "click notebook-add-text", "wait-shown notebook-editor:2", "keys ## Notes", "wait-editor ## Notes",
                  "click notebook-edit", "wait-hidden notebook-editor:2",
                  "click notebook-more", "wait-shown notebook-up", "click notebook-up",
                  "wait-hidden notebook-up", "click notebook-more", "wait-shown notebook-down", "click notebook-down",
                  "wait-hidden notebook-down", "click notebook-save",
                  "sleep 300", f"expect-file {p}/report.ipynb print(75 + 30)", f"expect-file {p}/report.ipynb ## Notes",
                  "click notebook-run-all", "wait-shown notebook-confirm-run", "click notebook-cancel-run",
                  "wait-hidden notebook-confirm-run", "expect-hidden notebook-stop"])
    steps.extend([f"open-file {p}/prices.sqlite", "wait-shown reader-row:0", "click reader-row:0",
                  "wait-shown reader-row:4", "sleep 300", "shot sqlite", "click reader-close"])
    steps += [f"open-file {p}/price.svg", "wait-editor <circle", "wait-shown editor-open-browser",
              "click editor-open-browser", "wait-browser price.svg", "wait-page front awake",
              "sleep 900", "web-shot svg", "sleep 500"]
    media = shutil.which("ffmpeg")
    if media:
        for source, options, name in [
            ("testsrc2=duration=2:size=320x180:rate=24", ["-c:v", "libx264", "-pix_fmt", "yuv420p"], "video.mp4"),
            ("anullsrc=r=44100:cl=stereo", ["-t", "2"], "audio.wav"),
        ]:
            subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", source, *options, p / name], check=True)
            steps += [f"open-file {p}/{name}", f"wait-browser {name}", "wait-page front awake",
                      "sleep 1000", "expect-playing", f"web-shot {name}", "sleep 900"]
    steps.append("quit")
    env = dict(os.environ, TERNARYCODE_DATA_DIR=str(folder / "data"), TERNARYCODE_DEV_WAIT="9",
               TERNARYCODE_SHOT_DIR=str(folder / "shots"), TERNARYCODE_DEV_KEYRING_DIR=str(folder / "keyring"),
               TERNARYCODE_DEV_SCRIPT=";; ".join(steps))
    result = subprocess.run([binary], env=env, capture_output=True, timeout=225)
    (folder / "test.log").write_bytes(result.stderr)
    for line in result.stderr.decode(errors="replace").splitlines():
        if re.search(r"DEVTEST (FAIL|DONE)|panicked", line):
            print(line)
    assert result.returncode == 0 and b"DEVTEST DONE" in result.stderr and b"DEVTEST FAIL" not in result.stderr
    if media:
        assert result.stderr.count(b"DEVTEST PASS: expect-playing") == 2

    notebook = json.loads((p / "report.ipynb").read_text())
    assert notebook["cells"][1]["outputs"][0]["text"] == ["100"]
    assert notebook["cells"][1]["execution_count"] == 3
    assert notebook["cells"][2]["cell_type"] == "markdown"
    assert notebook["metadata"]["language_info"]["name"] == "python"

    # Restore an older version through the actual UI after the process has exited.
    history = folder / "data" / "local-history.json"
    assert history.stat().st_mode & 0o077 == 0
    assert any("orderFee(1)" in version["text"] for version in json.loads(history.read_text()))
    restart = ["sleep 1200", f"goto {p}/usage.txt 0 0", "wait-active usage.txt", "wait-editor newFee(1)",
               *reader("History"), "wait-shown history-picker", "click history-picker", "wait-shown history-version:1",
               "click history-version:1", "sleep 300", "wait-shown restore-snapshot", "shot history-restart",
               "click restore-snapshot", "wait-editor orderFee(1)", f"expect-file {p}/usage.txt newFee(1)", "quit"]
    env["TERNARYCODE_DEV_SCRIPT"] = ";; ".join(restart)
    result = subprocess.run([binary], env=env, capture_output=True, timeout=70)
    (folder / "restart.log").write_bytes(result.stderr)
    for line in result.stderr.decode(errors="replace").splitlines():
        if re.search(r"DEVTEST (FAIL|DONE)|panicked", line):
            print("Restart:", line)
    assert result.returncode == 0 and b"DEVTEST DONE" in result.stderr and b"DEVTEST FAIL" not in result.stderr


if __name__ == "__main__":
    main()
