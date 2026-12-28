"""Real macOS Git diff and clipboard. Replaces the clipboard with a review prompt."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-review-")).resolve()
print(work, flush=True)
repo, data = work / "repo", work / "data"
repo.mkdir()
data.mkdir()
(data / "settings.json").write_text(json.dumps(dict(check_updates=False, window=[20, 30, 1350, 840])))
(repo / "main.rs").write_text("fn main() {}\n")
for args in [["init", "-q", "-b", "main"], ["add", "."],
             ["-c", "user.name=Test", "-c", "user.email=test@localhost", "commit", "-qm", "Base"]]:
    subprocess.run(["git", *args], check=True, cwd=repo)
(repo / "main.rs").write_text('fn main() { println!("Hello"); }\n')
steps = ["sleep 1000", f"action add-project-shell {repo}", "sleep 1400", "action review",
         "wait-review Modified:main.rs", "wait-shown review-mark", "click review-mark",
         "wait-shown review-marked", "wait-shown diff-line:new:1", "click diff-line:new:1",
         "wait-shown review-comment-input", "click review-comment-input", "keys Check greeting",
         "sleep 300", "click review-comment-save", "wait-shown review-comments-copy",
         "click review-comments-copy", "sleep 450", "shot review", "click review-comments-send",
         "sleep 500", "wait-shown review-comments-copy", "click review-marked", "wait-shown review-mark", "quit"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="8", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as log:
    result = subprocess.run([app], cwd=repo, stdout=log, stderr=log, env=env, timeout=50)
assert result.returncode == 0 and "DEVTEST DONE" in (work / "log").read_text()
text = subprocess.check_output(["pbpaste"], text=True)
assert "main.rs:1" in text and "Check greeting" in text and "Hello" in text
print("PASS: review mark, inline comment, clipboard, no shell fallback")
