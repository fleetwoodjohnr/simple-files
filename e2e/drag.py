"""Files dragged out of the window into another application, and dropped in from one."""
import os, subprocess, sys, time
from wd import Session
import xkeys

app, shots, home = sys.argv[1:4]
display = os.environ["E2E_DISPLAY"]
env = {**os.environ, "DISPLAY": display, "GDK_BACKEND": "x11"}
env.pop("WAYLAND_DISPLAY", None)
here = os.path.dirname(os.path.abspath(__file__))


def other(*args):
    p = subprocess.Popen([sys.executable, "-B", f"{here}/dnd.py", *args], env=env, stdout=subprocess.PIPE, text=True)
    assert p.stdout.readline().strip() == "ready"
    time.sleep(0.5)
    return p


def middle(s, xpath):
    s.wait(xpath)
    x, y = s.js("const r = document.evaluate(arguments[0], document, null, 9, null).singleNodeValue.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]", xpath)
    # The window sits at the top left of a display without a window manager.
    wx, wy = s.js("return [window.screenX, window.screenY]")
    return int(wx + x), int(wy + y)


def row(name):
    return f"//*[@role='row' or @role='option'][@data-key][.//*[normalize-space()='{name}']]"


s = Session(app, shots)
s.click("//nav[@aria-label='Places']//button[normalize-space()='Downloads']")
mouse = xkeys.Mouse(display)

target = other("target")
x, y = middle(s, row("alpha.txt"))
mouse.move(x, y)
mouse.button(True)
mouse.move(x + 60, y + 10)
mouse.move(1290, 300, 40)
time.sleep(0.5)
mouse.button(False)
time.sleep(1)
target.kill()
got = target.stdout.read().strip()
print("dragged out ->", got or "NOTHING")
assert got.endswith("/Downloads/alpha.txt"), got
assert os.path.exists(f"{home}/Downloads/alpha.txt"), "dragging out must not remove the file"

source = other("source", f"{home}/Documents/notes.md")
mouse.move(1290, 300)
mouse.button(True)
mouse.move(1260, 320)
mouse.move(600, 500, 40)
time.sleep(0.5)
mouse.button(False)
s.wait(row("notes.md"), 10)
source.kill()
assert os.path.exists(f"{home}/Downloads/notes.md") and os.path.exists(f"{home}/Documents/notes.md")
print("dropped in -> Downloads/notes.md (copied, original kept)")
s.shot("after-drag")
s.close()
