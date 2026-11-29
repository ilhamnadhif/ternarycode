#!/usr/bin/env python3
"""Real agents answered from the phone's side: drives TernaryCode's Mobile Companion API
(`/api/pair`, `/api/state`, `/api/pane/<id>/input`, `/api/pane/<id>/answer`) as the phone does,
against a real Claude Code, Codex or Antigravity CLI in a pane, and checks every kind of question
the phone wraps: trust, a command's permission (yes; no with a note), questions with choices
(one, several ticked, typed in), a plan to approve or change, and that a stale answer is refused.
What each answer does is checked on disk or in the agent's own transcript on screen.

    e2e_agent_prompts.py INFO.json AGENT PROJECT_DIR

The agent is started in the project's pane before (the dev script types the command this file's
START names: a shell alone is not listed to the phone). INFO.json is what the dev step
`expect-companion-url` writes. Results go to INFO.json.AGENT.result
(PASS/FAIL lines, then DONE). Uses the agents' real sign-ins: each run costs a few small prompts.
"""

import json
import os
import sys
import time
import traceback
import urllib.error
import urllib.request

INFO, AGENT, PROJ = sys.argv[1], sys.argv[2], os.path.realpath(sys.argv[3])
OUT = f"{INFO}.{AGENT}.result"
info = json.load(open(INFO))
BASE = f"http://127.0.0.1:{info['port']}"
lines = []
TOKEN = None
PANE = None


def note(text):
    lines.append(text)
    with open(OUT + ".partial", "w") as f:
        f.write("\n".join(lines) + "\n")


def check(cond, what):
    note(("PASS " if cond else "FAIL ") + what)
    return cond


def call(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if TOKEN:
        req.add_header("Authorization", "Bearer " + TOKEN)
    try:
        with urllib.request.urlopen(req, timeout=10) as r:
            return r.status, json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        try:
            return e.code, json.loads(e.read() or b"{}")
        except Exception:
            return e.code, {}


def state():
    return call("GET", "/api/state")[1]


def pane():
    snap = state()
    name = os.path.basename(PROJ)
    panes = [p for p in snap.get("panes", []) if p.get("project_name") == name]
    if PANE is not None:
        panes = [p for p in panes if p["id"] == PANE] or panes
    return panes[0] if panes else None


def wait(pred, timeout, what):
    end = time.time() + timeout
    last = None
    while time.time() < end:
        p = pane()
        last = p
        if p is not None:
            try:
                got = pred(p)
            except Exception:
                got = None
            if got:
                return p
        time.sleep(0.4)
    tail = (last or {}).get("output", "")[-1500:]
    raise TimeoutError(f"{what} (timed out); screen tail:\n{tail}")


def settle(seconds=2.0, timeout=180, agent=True):
    """Waits until the agent (or the shell) has been idle (nothing asked, not working, screen
    unchanged) for a moment."""
    end = time.time() + timeout
    since, last = None, None
    while time.time() < end:
        p = pane()
        quiet = p is not None and (idle(p) if agent else not p.get("prompt"))
        if quiet and last is not None and p.get("output") == last:
            since = since or time.time()
            if time.time() - since >= seconds:
                return p
        else:
            since = None
        last = p.get("output") if p else None
        time.sleep(0.3)
    raise TimeoutError("agent did not settle")


def send(text, enter=True, agent=True):
    if enter:
        settle(agent=agent)
    s, _ = call("POST", f"/api/pane/{PANE}/input", {"text": text, "enter": enter})
    assert s == 200, s


def action(kind):
    s, _ = call("POST", f"/api/pane/{PANE}/input", {"action": kind})
    assert s == 200, s


def answer(p, **kw):
    q = p["prompt"]
    body = {"prompt_id": q["id"], **kw}
    if os.environ.get("E2E_DEBUG"):
        note("DEBUG prompt " + json.dumps({k: q.get(k) for k in ("id", "title", "question", "notes", "options", "step", "detail")})[:3000])
    s, r = call("POST", f"/api/pane/{PANE}/answer", body)
    check(s == 200, f"answer accepted ({q['kind']}: {q['title']!r} -> {kw}) [{s} {r}]")
    return s


def opt(p, starts):
    for o in p["prompt"]["options"]:
        if o["label"].lower().startswith(starts.lower()):
            return o["index"]
    raise AssertionError(f"no option {starts!r} in {[o['label'] for o in p['prompt']['options']]}")


def role(p, r):
    for o in p["prompt"]["options"]:
        if o["role"] == r:
            return o["index"]
    raise AssertionError(f"no {r} option in {p['prompt']['options']}")


def asked(kind, has=""):
    def f(p):
        q = p.get("prompt")
        if not q or q["kind"] != kind:
            return False
        blob = json.dumps(q)
        return has.lower() in blob.lower()
    return f


def idle(p):
    a = p.get("activity") or {}
    return p.get("agent") == AGENT and not p.get("prompt") and not a.get("working")


def on_screen(text):
    return lambda p: text in p.get("output", "") and not (p.get("activity") or {}).get("working")


def exists(name):
    return os.path.exists(os.path.join(PROJ, name))


def stale_refused():
    s, r = call("POST", f"/api/pane/{PANE}/answer", {"prompt_id": "0000000000000000", "option": 0})
    check(s == 409, f"an answer to a question not asked is refused ({s} {r})")


START = {
    "claude": "claude --permission-mode default",
    "codex": "codex -a on-request -s workspace-write",
    "antigravity": "agy --mode accept-edits",
}


def trust_first(ready):
    p = wait(lambda p: asked("trust")(p) or ready(p), 90, f"{AGENT} trust question or ready")
    if p.get("prompt"):
        q = p["prompt"]
        check(len(q["options"]) >= 2, f"trust question has its choices {[o['label'] for o in q['options']]}")
        # Approve picks the Yes line, wherever the cursor is (Claude Code starts on "No, exit").
        action("approve")
        wait(ready, 90, f"{AGENT} ready after trusting")
        check(True, f"{AGENT} started after Approve on the trust question")


def claude():
    trust_first(lambda p: idle(p) and "❯" in p.get("output", ""))
    p = pane()
    check((p.get("activity") or {}).get("mode") == "manual mode", f"mode chip reads manual mode ({p.get('activity')})")
    history_part()

    send("Run this exact bash command and nothing else: touch c_bash_ok.txt")
    p = wait(asked("permission", "c_bash_ok"), 150, "bash permission")
    q = p["prompt"]
    check(q["title"] == "Bash command" and q["detail"] == "touch c_bash_ok.txt", f"bash permission read ({q['title']!r}, {q.get('detail')!r})")
    stale_refused()
    answer(p, option=role(p, "allow"))
    wait(lambda p: exists("c_bash_ok.txt"), 60, "c_bash_ok.txt made")
    check(exists("c_bash_ok.txt"), "Allow ran the command")
    wait(idle, 120, "claude idle after the command")

    send("Run this exact bash command and nothing else: touch c_denied.txt")
    p = wait(asked("permission", "c_denied"), 150, "second bash permission")
    answer(p, option=role(p, "deny"), text="Do not run it. Reply with only the word SKIPPED.")
    wait(on_screen("SKIPPED"), 150, "claude replies SKIPPED")
    check(not exists("c_denied.txt"), "No with a note: nothing ran and the note reached Claude")

    send("Use the AskUserQuestion tool now (no other tools) to ask me two questions at once. Question 1, header Color: "
         "Which color do you like? single choice with options Red, Green, Blue. Question 2, header Toppings: Which toppings? "
         "multiSelect true with options Cheese, Ham, Olives.")
    p = wait(asked("question", "color"), 150, "question 1")
    q = p["prompt"]
    check((q.get("step") or {}).get("total") == 2, f"two questions shown as steps ({q.get('step')})")
    answer(p, option=opt(p, "Green"))
    p = wait(lambda p: asked("question", "topping")(p) and p["prompt"].get("multi"), 60, "question 2 (several)")
    answer(p, checked=[opt(p, "Cheese"), opt(p, "Olives")])
    p = wait(asked("question", "Review your answers"), 60, "review")
    answer(p, option=opt(p, "Submit answers"))
    p = wait(on_screen("Cheese, Olives"), 120, "answers reach Claude")
    check("→ Green" in p["output"] and "→ Cheese, Olives" in p["output"], "one choice and two ticks reached Claude")

    send("Use AskUserQuestion with one question: Which name should the greeting use? options Ana, Budi.")
    p = wait(asked("question", "name"), 150, "name question")
    answer(p, option=role(p, "text"), text="Citra")
    p = wait(on_screen("→ Citra"), 120, "typed answer reaches Claude")
    check("→ Citra" in p["output"], "a typed answer reached Claude")

    plan_part()


def plan_part():
    # Plan mode: a fresh Claude Code in plan mode in the same (trusted) folder.
    send("\x03", enter=False)
    time.sleep(0.6)
    send("\x03", enter=False)
    wait(lambda p: p.get("agent") != "claude" or "claude" not in (p.get("label") or "").lower(), 30, "claude exits")
    time.sleep(1.5)
    send("claude --permission-mode plan", agent=False)
    wait(lambda p: idle(p) and (p.get("activity") or {}).get("mode") == "plan mode", 90, "claude in plan mode")
    send("Plan (do not execute yet) adding greet.py that prints Hello Ana, then present the plan with ExitPlanMode.")
    p = wait(asked("plan"), 240, "plan approval")
    check("Ana" in (p["prompt"].get("detail") or ""), "the plan's text is sent whole")
    answer(p, option=role(p, "text"), text="Use the name Dewi instead of Ana.")
    p = wait(lambda p: asked("plan")(p) and "Dewi" in (p["prompt"].get("detail") or ""), 240, "revised plan")
    check(True, "Tell Claude what to change: the plan came back changed")
    answer(p, option=opt(p, "Yes, manually"))
    p = wait(asked("permission", "greet.py"), 180, "write permission for greet.py")
    check(p["prompt"]["detail_kind"] in ("diff", "text"), f"the new file is shown ({p['prompt'].get('detail_kind')})")
    answer(p, option=role(p, "allow"))
    wait(lambda p: exists("greet.py"), 90, "greet.py written")
    check("Dewi" in open(os.path.join(PROJ, "greet.py")).read(), "approved plan was carried out with the change")
    send("\x03", enter=False)
    time.sleep(0.6)
    send("\x03", enter=False)


def codex():
    trust_first(lambda p: idle(p) and "Ask Codex" in p.get("output", ""))
    history_part()
    send("Run this exact command, it needs network so request escalated permissions for it: curl -sI https://example.com")
    p = wait(asked("permission", "curl"), 150, "codex command approval")
    q = p["prompt"]
    check(q["detail"] == "curl -sI https://example.com" and any(n.startswith("Reason:") for n in q.get("notes", [])),
          f"command and reason read ({q.get('detail')!r})")
    check([o.get("key") for o in q["options"]][:2] == ["y", "p"], "Codex's own keys kept")
    stale_refused()
    answer(p, option=role(p, "allow"))
    p = wait(lambda p: idle(p) and ("HTTP/" in p["output"] or "200" in p["output"]), 150, "curl ran")
    check(True, "Allow ran the command")

    send("Run this exact command, it needs network so request escalated permissions for it: curl -sI https://example.org")
    p = wait(asked("permission", "example.org"), 150, "second approval")
    answer(p, option=role(p, "deny"), text="Do not run it. Reply with only the word SKIPPED.")
    wait(on_screen("SKIPPED"), 150, "codex replies SKIPPED")
    check(True, "No with a note reached Codex")

    # Esc refuses: a third command that needs the network (always asked for, wherever the
    # folder is; a write outside the folder is not asked for under $TMPDIR).
    send("Run this exact command, it needs network so request escalated permissions for it: curl -sI https://example.net")
    p = wait(asked("permission", "example.net"), 150, "third approval")
    answer(p, cancel=True)
    p = wait(lambda p: not p.get("prompt"), 30, "approval closed")
    check("HTTP/" not in p["output"].split("example.net")[-1], "Esc refused the command")
    send("\x03", enter=False)
    time.sleep(0.6)
    send("\x03", enter=False)


def antigravity():
    trust_first(lambda p: idle(p) and "for shortcuts" in p.get("output", ""))
    p = pane()
    check((p.get("activity") or {}).get("mode") == "accept-edits", f"mode chip reads accept-edits ({p.get('activity')})")
    history_part()
    send("Run this exact shell command using your command tool: curl -sI https://example.com")
    p = wait(asked("permission", "curl"), 150, "agy command permission")
    check(p["prompt"]["detail"] == "curl -sI https://example.com", f"command read ({p['prompt'].get('detail')!r})")
    stale_refused()
    answer(p, option=role(p, "allow"))
    wait(lambda p: idle(p) and "HTTP" in p["output"], 150, "curl ran")
    check(True, "Allow ran the command")

    send("Use your ask_question tool once with two questions: first Which size? options Small, Large. "
         "second Which extras? allowing multiple selections, options Cheese, Ham, Olives.")
    p = wait(asked("question", "size"), 150, "agy question 1")
    check((p["prompt"].get("step") or {}).get("total") == 2, "two questions shown as steps")
    answer(p, option=role(p, "text"), text="Medium")
    p = wait(lambda p: asked("question", "extras")(p) and p["prompt"].get("multi"), 60, "agy question 2")
    answer(p, checked=[opt(p, "Cheese"), opt(p, "Olives")])
    p = wait(on_screen("Cheese, Olives"), 120, "answers reach agy")
    check("Medium" in p["output"] and "Cheese, Olives" in p["output"], "typed answer and two ticks reached agy")

    send("Run this exact shell command using your command tool: curl -sI https://example.org")
    p = wait(asked("permission", "example.org"), 150, "second permission")
    answer(p, option=role(p, "deny"), text="Do not run it. Reply with only the word SKIPPED.")
    wait(on_screen("SKIPPED"), 150, "agy replies SKIPPED")
    check(True, "No with a note reached agy")
    send("\x03", enter=False)
    time.sleep(0.6)
    send("\x03", enter=False)


READY = {
    "claude": lambda p: idle(p) and "❯" in p.get("output", ""),
    "codex": lambda p: idle(p) and "Ask Codex" in p.get("output", ""),
    "antigravity": lambda p: idle(p) and "for shortcuts" in p.get("output", ""),
}


def history_part():
    """A long answer: the phone's live output has only its end, `/history` has all of it."""
    n = 150
    send(f"Reply with the whole numbers from 1 to {n}, each on its own line, as plain text: no code block, no tools, nothing else.")
    p = wait(lambda p: idle(p) and any(l.strip().endswith(str(n)) for l in p.get("output", "").splitlines()), 240, "the long answer")
    time.sleep(1.0)

    def numbers(text):
        got = set()
        for l in text.splitlines():
            t = l.strip().lstrip("⏺•>─│ ").strip()
            if t.isdigit():
                got.add(int(t))
        return got

    live = numbers(pane()["output"])
    # The agent writes its file a moment after its screen shows the answer.
    t0 = time.time()
    while True:
        s, h = call("GET", f"/api/pane/{PANE}/history?lines=10000")
        if s != 200 or set(range(1, n + 1)) <= numbers(h.get("text", "")) or time.time() - t0 > 20:
            break
        time.sleep(0.5)
    note(f"INFO history complete after {time.time() - t0:.1f}s")
    check(s == 200, f"history answered ({s})")
    full = numbers(h.get("text", ""))
    note(f"INFO live output has {len(live)} of the numbers, history {len(full)} ({h.get('lines')} lines, more={h.get('more')}, {h.get('source')})")
    # Claude Code and Codex draw on the alternate screen (no scrollback): their conversation file.
    want = "terminal" if AGENT == "antigravity" else "transcript"
    check(h.get("source") == want, f"read from the {want} ({h.get('source')})")
    check(len(live) < n, "the live output alone misses the start of the answer")
    check(set(range(1, n + 1)) <= full, "history has the whole answer, from its first line")
    s, few = call("GET", f"/api/pane/{PANE}/history?lines=20")
    check(s == 200 and few.get("lines") == 20 and few.get("more") is True, f"a few lines, and more above ({few.get('lines')}, {few.get('more')})")
    check(call("GET", "/api/pane/999999/history")[0] == 404, "an unknown pane is 404")


def main():
    global TOKEN, PANE
    s, r = call("POST", "/api/pair", {"token": info["token"], "device_name": "e2e-phone"})
    assert s == 200, (s, r)
    TOKEN = r["device_token"]
    p = wait(lambda p: p, 60, "the project's pane")
    PANE = p["id"]
    only = os.environ.get("E2E_ONLY")
    if only == "history":
        trust_first(READY[AGENT])
        history_part()
        return
    if only == "plan":
        trust_first(lambda p: idle(p) and "❯" in p.get("output", ""))
        plan_part()
        return
    {"claude": claude, "codex": codex, "antigravity": antigravity}[AGENT]()


try:
    main()
except Exception as e:  # noqa: BLE001
    note("FAIL " + "".join(traceback.format_exception_only(type(e), e)).strip())
finally:
    note("DONE")
    os.replace(OUT + ".partial", OUT)
