"""Drives scripts/update-rehearsal.sh: refusals first, then a real self-update.

Usage: update.py TMP PORT REPO [after]"""
import hashlib, json, subprocess, sys, time

from wd import Session

tmp, port, repo = sys.argv[1:4]
www, work, shots = f"{tmp}/www", f"{tmp}/work", f"{tmp}/shots"
app = f"{tmp}/installed.AppImage"
NAME = "Simple-Files_0.1.1_linux-x86_64.AppImage"
CTRL = "\ue009"
now = int(time.time())


def sha(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def button(text):
    return f"//*[@role='dialog']//button[normalize-space(.)='{text}']"


def says(text):
    return f"//*[contains(normalize-space(.), '{text}') and not(*[contains(normalize-space(.), '{text}')])]"


def settings(s):
    s.wait("//*[@role='tab']")
    s.chord(CTRL, ",")
    s.wait(button("Check now") + "|" + button("Restart to update"), 60)


import os
os.makedirs(shots, exist_ok=True)

# The second run, with a new driver: the old session cannot follow an app that replaces itself.
if sys.argv[4:] == ["after"]:
    s = Session(app, shots)
    settings(s)
    s.wait(says("Version 0.1.1"))
    s.shot("updated")
    s.close()
    print("update rehearsal passed")
    sys.exit(0)


def sign(path, key="test", version=None):
    args = ["npx", "tauri", "signer", "sign", "-f", f"{work}/{key}.key", "-p", ""]
    if version:
        args += ["--app-version", version]
    subprocess.run(args + [path], check=True, capture_output=True, cwd=repo)
    return open(path + ".sig").read().strip()


signature = sign(f"{www}/{NAME}", version="0.1.1")
good_hash = sha(f"{www}/{NAME}")
issued = [now - 1000]


def publish(version="0.1.1", expires=None, key="test", tamper=False, digest=good_hash):
    """Writes release information, each newer than the last."""
    issued[0] += 1
    meta = {"version": version, "issued": issued[0], "expires": expires or now + 86400, "min_version": "0.1.0", "artifacts": {NAME: digest}}
    path = f"{www}/release-meta.json"
    open(path, "w").write(json.dumps(meta))
    sign(path, key)
    if tamper:
        open(path, "w").write(json.dumps(meta).replace('"min_version"', '"min_version" '))
    plat = {"url": f"http://127.0.0.1:{port}/{NAME}", "signature": signature}
    feed = {"version": version, "notes": "Rehearsal release", "pub_date": "2026-01-01T00:00:00Z",
            "platforms": {"linux-x86_64": plat, "linux-x86_64-appimage": plat}}
    json.dump(feed, open(f"{www}/latest.json", "w"))


def check(s, expect, what):
    s.click(button("Check now"))
    s.wait(says(expect), 120)
    print("ok ", what, flush=True)
    time.sleep(8)  # let the message disappear before the next case


old_hash = sha(app)
publish(tamper=True)
s = Session(app, shots)
settings(s)
s.wait(says("Version 0.1.0"))
check(s, "not signed by Simple Files", "altered release information refused")
publish(key="other")
check(s, "not signed by Simple Files", "another key refused")
publish(version="0.0.9")
check(s, "up to date", "an older version is not installed")
publish(expires=now - 10)
check(s, "has expired", "expired information not installed")
publish(digest="0" * 64)
check(s, "does not match the signed release information", "a download that differs from the signed hash refused")
assert sha(app) == old_hash, "a refused update changed the app"
publish()
s.click(button("Check now"))
s.wait(button("Restart to update"), 180)
assert sha(app) == good_hash, "the AppImage was not replaced"
print("ok  the good release replaced the AppImage", flush=True)
s.shot("ready")
try:
    s.click(button("Restart to update"))
except RuntimeError:
    pass  # the app left before the driver could answer
time.sleep(8)
running = subprocess.run(["pgrep", "-f", app], capture_output=True).returncode == 0
assert running, "the app did not come back after restarting"
print("ok  the app restarted itself", flush=True)
