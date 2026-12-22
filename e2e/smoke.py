"""The main paths through the real app, checked against what ends up on disk."""
import os, sys, time
from wd import Session
import xkeys

app, shots, home = sys.argv[1:4]
CTRL, SHIFT, ALT, ENTER, ESC, DEL, F2, F3 = "\ue009", "\ue008", "\ue00a", "\ue007", "\ue00c", "\ue017", "\ue032", "\ue033"
PANE = "//section[@data-pane-active]"
DIALOG = "//*[@role='dialog']"


def at(*parts):
    return os.path.join(home, *parts)


def row(name, pane=PANE):
    return f"{pane}//*[@data-key][.//span[normalize-space()='{name}']]"


def until(what, check, timeout=15):
    end = time.time() + timeout
    while time.time() < end:
        if check():
            print("ok ", what, flush=True)
            return
        time.sleep(0.2)
    s.shot("failed")
    raise SystemExit(f"FAILED: {what}")


def gone(xpath):
    return lambda: not s.els(xpath)


def go(place):
    s.click(f"//nav[@aria-label='Places']//button[normalize-space()='{place}']")


def pick(name):
    s.click(row(name))


def enter(name):
    pick(name)
    s.keys(ENTER)


def button(label):
    s.click(f"{DIALOG}//button[normalize-space()='{label}']")


def menu(name, item):
    """Right-clicks the file and picks from its menu, with the real pointer: after a WebDriver
    right-click, WebKit still believes the button is down."""
    s.wait(row(name))
    x, y = s.js("const r = document.evaluate(arguments[0], document, null, 9, null).singleNodeValue.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]", row(name))
    # The window is at the top left of a display without a window manager.
    wx, wy = s.js("return [window.screenX, window.screenY]")
    mouse = xkeys.Mouse(os.environ["E2E_DISPLAY"])
    mouse.move(int(wx + x), int(wy + y))
    mouse.button(True, 3)
    mouse.button(False, 3)
    s.click(f"//*[@role='menuitem'][contains(normalize-space(), '{item}')]")


def command(label):
    s.chord(CTRL, SHIFT, "p")
    s.type_into("//input[@aria-label='Find a command']", label.lower())
    s.keys(ENTER)


s = Session(app, shots)
s.wait("//*[@role='tab']")
s.window(1280, 820)
time.sleep(1)
s.shot("01-home")

go("Downloads")
s.wait(row("alpha.txt"))
assert not s.els(row(".hidden")), "hidden files are not shown at first"
s.chord(CTRL, "h")
until("Ctrl+H shows hidden files", lambda: s.els(row(".hidden")))
s.chord(CTRL, "h")

s.chord(CTRL, SHIFT, "n")
s.type_into("//input[@aria-label='New name']", "Stuff")
s.keys(ENTER)
until("new folder", lambda: os.path.isdir(at("Downloads", "Stuff")))
s.wait(row("Stuff"))

pick("alpha.txt")
s.chord(CTRL, "c")
enter("Stuff")
s.wait(f"{PANE}//*[normalize-space()='This folder is empty']")
s.chord(CTRL, "v")
until("copy and paste", lambda: os.path.exists(at("Downloads", "Stuff", "alpha.txt")))

s.wait(row("alpha.txt"))
s.chord(CTRL, "v")
s.wait(f"{DIALOG}//button[normalize-space()='Keep both']")
s.shot("02-conflict")
button("Keep both")
until("name conflict: keep both", lambda: len(os.listdir(at("Downloads", "Stuff"))) == 2)

pick("alpha.txt")
s.keys(DEL)
until("move to trash", lambda: not os.path.exists(at("Downloads", "Stuff", "alpha.txt")))
s.chord(CTRL, "z")
until("undo the trash", lambda: os.path.exists(at("Downloads", "Stuff", "alpha.txt")))

s.wait(row("alpha.txt"))
pick("alpha.txt")
s.keys(F2)
s.type_into("//input[@aria-label='New name']", "gamma.txt")
s.keys(ENTER)
until("rename", lambda: os.path.exists(at("Downloads", "Stuff", "gamma.txt")))
s.chord(CTRL, "z")
until("undo the rename", lambda: os.path.exists(at("Downloads", "Stuff", "alpha.txt")))

s.wait(row("alpha.txt"))
s.chord(CTRL, "a")
s.keys(F2)
s.wait(f"{DIALOG}//*[contains(., 'Rename 2 items')]")
s.type_into(f"{DIALOG}//label[.//*[normalize-space()='New name']]//input", "file-{n}")
s.shot("03-batch-rename")
button("Rename 2")
until("batch rename", lambda: sorted(os.listdir(at("Downloads", "Stuff"))) == ["file-1.txt", "file-2.txt"])
s.chord(CTRL, "z")
until("undo the batch rename", lambda: "alpha.txt" in os.listdir(at("Downloads", "Stuff")))

# Tabs.
tabs = lambda: len(s.els("//*[@role='tab']"))
s.chord(CTRL, "t")
until("new tab", lambda: tabs() == 2)
go("Pictures")
s.wait(row("card.png"))
s.chord(CTRL, "w")
until("close tab", lambda: tabs() == 1)
s.chord(CTRL, SHIFT, "t")
until("reopen closed tab", lambda: tabs() == 2 and s.els(row("card.png")))
s.chord(CTRL, "1")
until("Ctrl+1 selects the first tab", lambda: s.els(row("alpha.txt")))
s.chord(CTRL, "2")
command("Icons view")
s.wait(f"{PANE}//*[@role='option']//img")
s.shot("04-tabs-icons")

# Search.
go("Documents")
s.wait(row("notes.md"))
s.chord(CTRL, "f")
s.type_into("//input[@aria-label='Search']", "q3")
s.keys(ENTER)
until("search inside subfolders", lambda: s.els(row("q3.txt")))
s.click("//*[@aria-label='Search options']//label[contains(., 'Search inside files')]/input")
s.type_into("//input[@aria-label='Search']", "pineapple")
until("search inside files", lambda: s.els(f"{PANE}//*[@data-key][contains(., 'secret word')]"))
s.shot("05-content-search")
s.click("//*[@aria-label='Search options']//*[normalize-space()='Computer']")
s.type_into("//input[@aria-label='Search']", "main.rs")
until("whole-computer search", lambda: s.els(row("main.rs")))
s.click("//button[@aria-label='Clear search']")
s.wait(row("notes.md"))

# Previews.
s.chord(ALT, "p")
aside = "//aside[@aria-label='Preview']"
pick("notes.md")
until("markdown preview", lambda: s.els(f"{aside}//h1[normalize-space()='Notes']"))
pick("letter.docx")
until("Word document preview", lambda: s.els(f"{aside}//*[contains(., 'Fish & chips.')]"))
pick("q3.pdf")
until("PDF preview", lambda: s.els(f"{aside}//canvas"))
time.sleep(1)
s.shot("06-preview-pdf")
s.keys(" ")
s.wait(f"{DIALOG}//canvas")
s.keys(ESC)
until("Space opens the large preview and Esc closes it", gone(DIALOG))
enter("Reports")
pick("main.rs")
until("code preview", lambda: s.els(f"{aside}//*[contains(@class, 'hljs-keyword')]"))
go("Videos")
pick("clip.mp4")
until("video plays", lambda: s.js("const v = document.querySelector('aside video'); if (!v) return false; v.muted = true; if (v.paused) v.play().catch(() => {}); return v.currentTime > 0.5"), 30)
go("Music")
pick("tone.ogg")
until("audio plays", lambda: s.js("const a = document.querySelector('aside audio'); if (!a) return false; a.muted = true; if (a.paused) a.play().catch(() => {}); return a.currentTime > 0.5"), 30)
go("Videos")
pick("clip.mp4")
s.wait(f"{aside}//video")
s.shot("07-preview-video")
s.chord(ALT, "p")

# Archives.
go("Documents")
enter("reports.zip")
enter("Reports")
until("browse inside a zip", lambda: s.els(row("q3.txt")) and s.els(row("main.rs")))
s.shot("08-archive")
go("Documents")
menu("reports.zip", "Extract here")
until("extract beside what is already there", lambda: os.path.exists(at("Documents", "Reports (2)", "q3.txt")))
s.wait(row("Reports"))
pick("Reports")
command("Compress")
button("Create")
until("compress", lambda: os.path.exists(at("Documents", "Reports.zip")))

# Split view.
s.keys(F3)
until("split view", lambda: len(s.els("//section[@aria-label]")) == 2)
other = "(//section[@aria-label])[2]"
s.click(f"{other}//div[@data-doc-focus]")
go("Desktop")
s.click(row("notes.md", "(//section[@aria-label])[1]"))
s.chord(ALT, "c")
until("copy to the other pane", lambda: os.path.exists(at("Desktop", "notes.md")))
s.chord(CTRL, SHIFT, "d")
s.wait("//span[contains(@class, 'sr-only')]")
s.shot("09-split-compare")
s.keys(F3)

# Trash.
go("Desktop")
pick("notes.md")
s.keys(DEL)
until("trash from the pane", lambda: not os.path.exists(at("Desktop", "notes.md")))
go("Trash")
s.wait(row("notes.md"))
s.shot("10-trash")
menu("notes.md", "Restore")
until("restore from the trash", lambda: os.path.exists(at("Desktop", "notes.md")))

# The other views, settings and the dark theme.
go("Home folder")
command("Columns view")
enter("Documents")
s.wait(row("notes.md"))
s.shot("11-columns")
command("List view")
s.shot("12-list")
command("Details view")
s.chord(CTRL, ",")
s.wait(f"{DIALOG}//*[normalize-space()='Settings']")
s.click(f"{DIALOG}//*[normalize-space()='Dark']")
s.shot("13-settings-dark")
s.keys(ESC)
time.sleep(0.3)
s.shot("14-dark")

errors = s.js("return window.__errors || []")
assert not errors, errors
s.close()
print("smoke test passed")
