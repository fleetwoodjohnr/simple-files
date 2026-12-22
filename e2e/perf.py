"""Times the start, a folder of 100,000 files and a whole-computer search.
   E2E_APP=target/release/simple-files E2E_SKIP_BUILD=1 e2e/run.sh e2e/perf.py
WebDriver runs without GPU compositing in a virtual display, so these are upper bounds."""
import os, sys, time
from wd import Session

app, shots, home = sys.argv[1:4]
CTRL, ENTER = "\ue009", "\ue007"
COUNT = 100_000

big = os.path.join(home, "Big")
os.makedirs(big)
for i in range(COUNT):
    os.close(os.open(os.path.join(big, f"file-{i:06}.txt"), os.O_CREAT | os.O_WRONLY, 0o600))

start = time.time()
s = Session(app, shots)
s.wait("//*[@role='tab']")
print(f"window with its first tab: {time.time() - start:.2f} s (includes starting WebDriver)", flush=True)

s.chord(CTRL, "l")
s.type_into("//input[@aria-label='Location']", big)
s.js("""window.__done = 0
const t0 = () => { window.__t0 = performance.now(); removeEventListener('keydown', t0, true) }
addEventListener('keydown', t0, true)
new MutationObserver((_, o) => {
  if ([...document.querySelectorAll('footer span')].some(e => e.textContent === '100,000 items')) {
    o.disconnect()
    requestAnimationFrame(() => requestAnimationFrame(() => { window.__done = performance.now() - window.__t0 }))
  }
}).observe(document.body, { subtree: true, childList: true, characterData: true })""")
s.keys(ENTER)
end = time.time() + 120
while not s.js("return window.__done"):
    assert time.time() < end, "the folder never finished loading"
    time.sleep(0.2)
print(f"open a folder of 100,000 files: {s.js('return window.__done') / 1000:.2f} s", flush=True)

ms = s.js_async("""const done = arguments[0]
const el = document.querySelector('[data-doc-focus]')
const t0 = performance.now()
el.scrollTop = el.scrollHeight
requestAnimationFrame(() => requestAnimationFrame(() => done(performance.now() - t0)))""")
assert s.els("//*[@data-key][.//span[normalize-space()='file-099999.txt']]"), "the last file is not shown"
print(f"jump to the end of it: {ms:.0f} ms", flush=True)

invoke = """const [cmd, args, done] = arguments
const t0 = performance.now()
window.__TAURI_INTERNALS__.invoke(cmd, args).then(r => done([performance.now() - t0, r]), e => done([0, String(e.message || e)]))"""
s.js_async(invoke, "index_rebuild", {})
end = time.time() + 120
while True:
    _, status = s.js_async(invoke, "index_status", {})
    if not status["building"] and status["names"] >= COUNT:
        break
    assert time.time() < end, f"the index never finished: {status}"
    time.sleep(0.5)
ms, hits = s.js_async(invoke, "index_search", {"text": "file-054321", "kind": ""})
assert len(hits) == 1, hits
print(f"search {status['names']:,} indexed names: {ms:.0f} ms", flush=True)
s.close()
