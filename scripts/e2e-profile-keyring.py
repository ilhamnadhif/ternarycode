"""macOS. Create a disposable API key via Accounts, check Keychain, then remove it in Accounts."""
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile

app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-keyring-")).resolve()
print(work, flush=True)
repo, data = work / "repo", work / "data"
repo.mkdir()
data.mkdir()
settings = data / "settings.json"
settings.write_text(json.dumps(dict(check_updates=False, window=[30, 30, 1250, 835], profiles=[
    dict(id="local", name="Temporary", agent="codex", enabled=False, use_default_auth=False)])))
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_WAIT="8", TERNARYCODE_DEV_FAIL_FAST="1")
marker = "test-" + secrets.token_hex(20)


def edit(name, change):
    steps = ["sleep 1200", f"action add-project {repo}", "sleep 950", "action profiles",
             "wait-shown profile-more:local", "click profile-more:local", "click profile-edit:local",
             "wait-shown profile-key", "sleep 400", "click profile-key", "key cmd+a", change, "sleep 400",
             f"shot {name}", "click profile-save", "wait-hidden profile-editor-modal", "sleep 1450", "quit"]
    with (work / name).open("w") as out:
        result = subprocess.run([app], cwd=repo, stdout=out, stderr=out, timeout=50,
                                env={**env, "TERNARYCODE_DEV_SCRIPT":";; ".join(steps)})
    assert result.returncode == 0 and "DEVTEST DONE" in (work / name).read_text()
    assert marker not in settings.read_text()
    return next(p for p in json.loads(settings.read_text())["profiles"] if p["id"] == "local").get("api_key")


edit_result = edit("protect", "keys " + marker)
assert re.fullmatch(r"keyring://[A-Z2-9-]{29}", edit_result or "")
args = ["-s", "TernaryCode.NativeAPI", "-a", edit_result.split("//")[1]]
try:
    def exists():
        return subprocess.run(["/usr/bin/security", "find-generic-password", *args], capture_output=True).returncode == 0
    assert exists()
    assert not edit("clear", "key backspace")
    assert not exists()
finally:
    subprocess.run(["/usr/bin/security", "delete-generic-password", *args], capture_output=True)
print("PASS: account editor, no plaintext in settings, OS Keychain save and remove")
