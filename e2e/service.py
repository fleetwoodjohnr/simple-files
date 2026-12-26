"""What other programs ask of Simple Files over D-Bus: file dialogs, "Show in folder", and the
switch in Settings that sends them here. Also that no window can be led to another page, and that
previewing a document fetches nothing.   e2e/run.sh e2e/service.py       (needs python3-gi)"""
import contextlib, os, re, signal, subprocess, sys, threading, time, zipfile
from http.server import BaseHTTPRequestHandler, HTTPServer
from gi.repository import Gio, GLib
from wd import Session

app, shots, home = sys.argv[1:4]
CTRL, ENTER, ESC = "\ue009", "\ue007", "\ue00c"
PANE = "//section[@data-pane-active]"
DIALOG = "//*[@role='dialog']"
PORTAL = "org.freedesktop.impl.portal.desktop.simplefiles"
CHOOSER = "org.freedesktop.impl.portal.FileChooser"
SHOW = "org.freedesktop.FileManager1"


def at(*parts):
    return os.path.join(home, *parts)


def uri(*parts):
    return Gio.File.new_for_path(at(*parts)).get_uri()


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def read(path):
    with open(path) as f:
        return f.read()


def row(name):
    return f"{PANE}//*[@data-key][.//span[normalize-space()='{name}']]"


def until(what, check, timeout=15):
    end = time.time() + timeout
    while time.time() < end:
        if check():
            print("ok ", what, flush=True)
            return
        time.sleep(0.1)
    s.shot("failed")
    raise SystemExit(f"FAILED: {what}")


@contextlib.contextmanager
def closing():
    """The dialog may be gone before the driver can say that it clicked."""
    try:
        yield
    except RuntimeError as e:
        if "no such window" not in str(e):
            raise


def button(label, inside=""):
    with closing():
        s.click(f"{inside}//button[normalize-space()='{label}']")


class Ask:
    """A program waiting for its file dialog."""
    count = 0

    def __init__(self, method, title="", **options):
        Ask.count += 1
        self.handle = f"/org/freedesktop/portal/desktop/request/1_1/t{Ask.count}"
        self.reply = None
        before = set(s.windows())
        arguments = GLib.Variant("(osssa{sv})", (self.handle, "", "", title, options))
        self.thread = threading.Thread(target=self.call, args=(method, arguments))
        self.thread.start()
        end = time.time() + 20
        while not (new := set(s.windows()) - before) and time.time() < end and self.reply is None:
            time.sleep(0.1)
        assert new, f"no dialog opened: {self.reply}"
        s.switch(new.pop())
        s.wait("//footer//button[normalize-space()='Cancel']")

    def call(self, method, arguments):
        self.reply = bus.call_sync(PORTAL, "/org/freedesktop/portal/desktop", CHOOSER, method, arguments, None, 0, 60_000, None).unpack()

    def answer(self, what, response, *files):
        self.thread.join(15)
        assert self.reply, f"{what}: no answer"
        got = (self.reply[0], self.reply[1].get("uris", []))
        assert got == (response, list(files)), f"{what}: {got}"
        s.switch(main)
        until(what, lambda: s.windows() == [main])
        return self.reply[1]


def folder(*parts):
    return GLib.Variant("ay", at(*parts).encode() + b"\0")


class Listener(BaseHTTPRequestHandler):
    """Notes every request. Nothing may arrive."""
    seen = []

    def do_GET(self):
        Listener.seen.append(self.path)
        self.send_response(404)
        self.end_headers()

    def log_message(self, *_):
        pass


web = HTTPServer(("127.0.0.1", 0), Listener)
threading.Thread(target=web.serve_forever, daemon=True).start()
outside = f"http://127.0.0.1:{web.server_port}"

# As a package would install them.
write(at(".local/share/applications/Simple Files.desktop"), f"[Desktop Entry]\nType=Application\nName=Simple Files\nExec={app} %F\nMimeType=inode/directory;\n")
write(at(".local/share/applications/other.desktop"), "[Desktop Entry]\nType=Application\nName=Other\nExec=true %F\nMimeType=inode/directory;\n")
write(at(".local/share/xdg-desktop-portal/portals/simple-files.portal"), "[portal]\n")
write(at(".config/mimeapps.list"), "[Default Applications]\ninode/directory=other.desktop\n")
write(at(".config/xdg-desktop-portal/portals.conf"), "# mine\n[preferred]\ndefault=gtk\n")
write(at(".local/share/dbus-1/services/org.freedesktop.FileManager1.service"), "[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec=/usr/bin/true\n")
# A document with a picture that is on a server.
OOXML = "http://schemas.openxmlformats.org"
RELS = f'<Relationships xmlns="{OOXML}/package/2006/relationships"><Relationship Id="rId1" Type="{OOXML}/officeDocument/2006/relationships/'
with zipfile.ZipFile(at("Documents/remote.docx"), "w") as z:
    z.writestr("[Content_Types].xml", f'''<Types xmlns="{OOXML}/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/>
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>''')
    z.writestr("_rels/.rels", f'{RELS}officeDocument" Target="word/document.xml"/></Relationships>')
    z.writestr("word/_rels/document.xml.rels", f'{RELS}image" Target="{outside}/picture.png" TargetMode="External"/></Relationships>')
    z.writestr("word/document.xml", f'''<w:document xmlns:w="{OOXML}/wordprocessingml/2006/main" xmlns:r="{OOXML}/officeDocument/2006/relationships"
 xmlns:wp="{OOXML}/drawingml/2006/wordprocessingDrawing" xmlns:a="{OOXML}/drawingml/2006/main" xmlns:pic="{OOXML}/drawingml/2006/picture"><w:body>
<w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:p><w:r><w:drawing><wp:inline><wp:extent cx="900000" cy="900000"/><wp:docPr id="1" name="p"/>
<a:graphic><a:graphicData uri="{OOXML}/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="p"/><pic:cNvPicPr/></pic:nvPicPr>
<pic:blipFill><a:blip r:link="rId1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="900000" cy="900000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
</pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body></w:document>''')

s = Session(app, shots)
s.wait("//*[@role='tab']")
[main] = s.windows()


def environment():
    """The app's: a private D-Bus session, screen and home."""
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            found = dict(v.split("=", 1) for v in open(f"/proc/{pid}/environ").read().split("\0") if "=" in v)
            if os.path.samefile(f"/proc/{pid}/exe", app) and found.get("HOME") == home:
                return found
        except OSError:
            continue
    raise SystemExit("the app is not running")


flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
env = environment()
bus = Gio.DBusConnection.new_for_address_sync(env["DBUS_SESSION_BUS_ADDRESS"], flags, None, None)


def ask_bus(method, name):
    return bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", method, GLib.Variant("(s)", (name,)), None, 0, 5000, None).unpack()[0]


def owner(name):
    return ask_bus("GetNameOwner", name) if ask_bus("NameHasOwner", name) else None


until("the dialogs service is there", lambda: owner(PORTAL))
assert not owner(SHOW), "“Show in folder” is taken only when the switch is on"

# ---------- file dialogs ----------
filters = [("Text", [(0, "*.[tT][xX][tT]")]), ("Pictures", [(1, "image/png")])]
kinds = lambda now: {"filters": GLib.Variant("a(sa(us))", filters), "current_filter": GLib.Variant("(sa(us))", filters[now])}
several = GLib.Variant("b", True)

ask = Ask("OpenFile", "Pick some text", multiple=several, current_folder=folder("Downloads"), **kinds(0))
s.wait("//h1[normalize-space()='Pick some text']")
write(at("Downloads/other.png"), "")
until("the filter hides other files", lambda: s.els(row("alpha.txt")) and not s.els(row("other.png")))
s.js("const x = document.querySelector('select[aria-label=\"Kinds of files\"]'); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(x, '1'); x.dispatchEvent(new Event('change', { bubbles: true }))")
until("another filter", lambda: s.els(row("other.png")) and not s.els(row("alpha.txt")))
s.js("const x = document.querySelector('select[aria-label=\"Kinds of files\"]'); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(x, '0'); x.dispatchEvent(new Event('change', { bubbles: true }))")
s.click(row("alpha.txt"))
s.chord(CTRL, "a")
s.shot("20-open")
button("Open", "//footer")
results = ask.answer("open several files", 0, uri("Downloads/alpha.txt"), uri("Downloads/beta.txt"))
assert results["current_filter"] == filters[0], results

ask = Ask("OpenFile", current_folder=folder("Documents"), directory=several)
s.click(row("Reports"))
s.shot("21-folder")
button("Select", "//footer")
ask.answer("choose a folder", 0, uri("Documents/Reports"))
ask = Ask("OpenFile", current_folder=folder("Documents/Reports"), directory=several)
assert not s.els(row("q3.txt")), "only folders are listed"
button("Select", "//footer")
ask.answer("choose the folder that is open", 0, uri("Documents/Reports"))

extras = [("enc", "_Encoding", [("a", "ASCII"), ("u", "UTF-8")], "u"), ("bak", "Keep a copy", [], "false")]
ask = Ask("SaveFile", current_folder=folder("Downloads"), current_name=GLib.Variant("s", "../alpha.txt"), choices=GLib.Variant("a(ssa(ss)s)", extras))
s.click("//footer//input[@type='checkbox']")
s.shot("22-save")
s.click("//input[@aria-label='File name']")
s.keys(ENTER)
s.wait(f"{DIALOG}//*[contains(., 'Replace this file?')]")
button("Cancel", DIALOG)
assert ask.reply is None, "nothing is answered before the person agrees"
button("Save", "//footer")
button("Replace", DIALOG)
results = ask.answer("save over a file, after asking", 0, uri("Downloads/alpha.txt"))
assert results["choices"] == [("enc", "u"), ("bak", "true")], results
ask = Ask("SaveFile", current_folder=folder("Downloads"))
s.type_into("//input[@aria-label='File name']", "new name.txt")
button("Save", "//footer")
ask.answer("save under a new name", 0, uri("Downloads/new name.txt"))
ask = Ask("SaveFiles", current_folder=folder("Downloads"), files=GLib.Variant("aay", [b"alpha.txt\0", b"z.txt\0"]))
button("Save here", "//footer")
ask.answer("save several files beside what is there", 0, uri("Downloads/alpha (2).txt"), uri("Downloads/z.txt"))

ask = Ask("OpenFile", current_folder=folder("Downloads"))
button("Cancel", "//footer")
ask.answer("cancel", 1)
ask = Ask("OpenFile", current_folder=folder("Downloads"))
s.wait(row("alpha.txt"))
with closing():
    s.keys(ESC)
ask.answer("Escape cancels", 1)
ask = Ask("OpenFile")
with closing():
    s.click("//button[@aria-label='Close window']")
ask.answer("closing the window cancels", 1)
ask = Ask("OpenFile")
bus.call_sync(PORTAL, ask.handle, "org.freedesktop.impl.portal.Request", "Close", None, None, 0, 5000, None)
ask.answer("the program takes its question back", 2)

s.switch(main)
told = s.js_async("const done = arguments[0]; window.__TAURI_INTERNALS__.invoke('pick_answer', { answer: { paths: ['/etc/passwd'], filter: null, extras: {}, replace: false } }).then(() => done('accepted'), (e) => done(e.message))")
assert "no longer waits" in told, told
print("ok  an ordinary window cannot answer")

# ---------- the switch ----------
def files():
    paths = [".config/mimeapps.list", ".config/xdg-desktop-portal/portals.conf", ".local/share/dbus-1/services/org.freedesktop.FileManager1.service"]
    return [read(at(p)) if os.path.exists(at(p)) else None for p in paths]


def flip():
    s.chord(CTRL, ",")
    s.click(f"{DIALOG}//*[@role='switch'][@aria-label='Default file manager']")


before = files()
flip()
until("the switch takes over “Show in folder”", lambda: owner(SHOW) and owner(SHOW) == owner(PORTAL))
s.shot("23-switch")
s.keys(ESC)
mime, portals, service = files()
assert re.search(r"inode/directory=Simple Files\.desktop", mime), mime
assert "# mine" in portals and "default=gtk" in portals and f"{CHOOSER}=simple-files" in portals, portals
assert f"'{app}'" in service and "--service" in service, service

show = lambda method, *names: bus.call_sync(SHOW, "/org/freedesktop/FileManager1", SHOW, method, GLib.Variant("(ass)", ([uri(n) for n in names], "")), None, 0, 5000, None)
show("ShowItems", "Documents/notes.md")
until("show a file in its folder", lambda: s.els(row("notes.md") + "[@aria-selected='true']"))
show("ShowFolders", "Pictures")
until("show a folder", lambda: s.els(row("card.png")))
show("ShowItemProperties", "Documents/notes.md")
until("show properties", lambda: s.els(f"{DIALOG}//*[normalize-space()='notes.md']"))
s.keys(ESC)

flip()
until("the switch gives it back", lambda: not owner(SHOW))
s.keys(ESC)
mime, portals, service = files()
assert "inode/directory=other.desktop" in mime and "Simple Files" not in mime, mime
assert [portals, service] == before[1:], (portals, service)
print("ok  the settings are as they were")

# ---------- nothing from outside ----------
s.click("//nav[@aria-label='Places']//button[normalize-space()='Documents']")
s.click(row("remote.docx"))
s.keys(" ")
# Without LibreOffice's Writer (or bubblewrap) the text is shown.
until("preview a document", lambda: s.els(f"{DIALOG}//canvas") or s.els(f"{DIALOG}//*[contains(., 'Hello')]"), 60)
s.keys(ESC)
s.js(f"location.href = '{outside}/page'; setTimeout(() => window.open('{outside}/window'), 0)")
time.sleep(1)
assert s.els("//*[@role='tab']"), "the window still shows the app"
assert not Listener.seen, Listener.seen
print("ok  no page and no picture was fetched")

s.close()

# ---------- started by D-Bus, for a portal that does nothing until it has an answer ----------
until("the app has ended", lambda: not owner(PORTAL))
DESKTOP = "org.freedesktop.portal.Desktop"
if owner(DESKTOP):
    os.kill(ask_bus("GetConnectionUnixProcessID", DESKTOP), signal.SIGKILL)
    until("the session's own portal has ended", lambda: not owner(DESKTOP))
FROZEN = f"""import os, signal
from gi.repository import Gio, GLib
request = GLib.Variant("(su)", ("{DESKTOP}", 0))
bus = Gio.bus_get_sync(Gio.BusType.SESSION)  # Without the variable it closes at once.
bus.call_sync("org.freedesktop.DBus", "/", "org.freedesktop.DBus", "RequestName", request, None, 0, -1, None)
os.kill(os.getpid(), signal.SIGSTOP)"""
frozen = subprocess.Popen([sys.executable, "-c", FROZEN], env=env)
until("a portal that answers nothing", lambda: owner(DESKTOP))
service = subprocess.Popen([app, "--service"], env=env, stderr=subprocess.DEVNULL)
try:
    until("dialogs are offered at once", lambda: owner(PORTAL), 5)
    bus.call_sync(PORTAL, "/org/freedesktop/portal/desktop", "org.freedesktop.DBus.Properties", "GetAll", GLib.Variant("(s)", (CHOOSER,)), None, 0, 5000, None)
    print("ok  and answered without waiting for the portal")
finally:
    service.kill()
    frozen.kill()
print("service test passed")
