"""Network folders against throwaway servers on this computer (rclone in podman), each sharing a
folder under NET that holds a hello.txt:
   webdav :18081 (no password), webdav :18084 and ftp :18082 (tester / pw)
   NET=/path/to/those/folders e2e/run.sh e2e/network.py
Leave TMPDIR unset: GVfs puts sockets under the test's runtime folder, and their paths must be short.
SFTP is not here: ssh ignores the throwaway home and would record the server in your ~/.ssh."""
import os, sys, time
from wd import Session
import xkeys

app, shots, home = sys.argv[1:4]
net = os.environ["NET"]
display = os.environ["E2E_DISPLAY"]
CTRL, SHIFT, ENTER, DEL = "\ue009", "\ue008", "\ue007", "\ue017"
RETURN = 0xFF0D


def row(name):
    return f"//section[@data-pane-active]//*[@data-key][.//span[normalize-space()='{name}']]"


def until(what, check, timeout=30):
    end = time.time() + timeout
    while time.time() < end:
        if check():
            print("ok ", what, flush=True)
            return
        time.sleep(0.3)
    s.shot("failed")
    raise SystemExit(f"FAILED: {what}")


def location(text):
    s.chord(CTRL, "l")
    s.type_into("//input[@aria-label='Location']", text)
    s.keys(ENTER)


with open(os.path.join(home, "Downloads", "up.txt"), "w") as f:
    f.write("uploaded\n")
s = Session(app, shots)
s.wait("//*[@role='tab']")

servers = [("dav", "dav://127.0.0.1:18081/", None), ("auth", "dav://tester@127.0.0.1:18084/", "pw"), ("ftp", "ftp://tester@127.0.0.1:18082/", "pw")]
mouse = xkeys.Mouse(display)
for kind, url, password in servers:
    print("--", kind, flush=True)
    s.click("//nav[@aria-label='Places']//button[normalize-space()='Downloads']")
    s.click(row("up.txt"))
    s.chord(CTRL, "c")
    time.sleep(0.5)
    location(url)
    if password:
        time.sleep(4)
        # The desktop's own password dialog, centred over the window; it takes the keys while
        # the pointer is over it.
        mouse.move(590, 380)
        for letter in password:
            xkeys.press(display, ord(letter))
        xkeys.press(display, RETURN)
    until(f"{kind}: connect and list", lambda: s.els(row("hello.txt")))
    s.shot(f"{kind}-listed")
    s.chord(CTRL, "v")
    until(f"{kind}: copy a file to the server", lambda: os.path.exists(f"{net}/{kind}/up.txt") and open(f"{net}/{kind}/up.txt").read() == "uploaded\n")
    s.chord(CTRL, SHIFT, "n")
    s.type_into("//input[@aria-label='New name']", "made")
    s.keys(ENTER)
    until(f"{kind}: new folder on the server", lambda: os.path.isdir(f"{net}/{kind}/made"))
    s.wait(row("up.txt"))
    s.click(row("up.txt"))
    s.keys(DEL)
    time.sleep(2)
    s.shot(f"{kind}-delete")
    if s.els("//*[@role='dialog']//button[contains(., 'Delete')]"):
        s.click("//*[@role='dialog']//button[contains(., 'Delete')]")
    until(f"{kind}: delete on the server", lambda: not os.path.exists(f"{net}/{kind}/up.txt"))
s.close()
print("network test passed")
