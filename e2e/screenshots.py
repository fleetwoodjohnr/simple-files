"""Takes the pictures in README.md:  e2e/run.sh e2e/screenshots.py, then copy them to docs/."""
import sys, time
from wd import Session

app, shots, home = sys.argv[1:4]
CTRL, F3, ALT = "\ue009", "\ue033", "\ue00a"

s = Session(app, shots)
s.wait("//*[@role='tab']")
s.window(1180, 720)


def go(place):
    s.click(f"//nav[@aria-label='Places']//button[normalize-space()='{place}']")
    time.sleep(1)


go("Home folder")
s.chord(CTRL, "t")
go("Pictures")
s.chord(CTRL, "t")
go("Documents")
s.chord(ALT, "p")
s.click("//*[@data-key][.//span[normalize-space()='notes.md']]")
time.sleep(1.5)
s.shot("files")
s.chord(ALT, "p")
s.keys(F3)
s.click("(//section[@aria-label])[2]//div[@data-doc-focus]")
go("Pictures")
s.shot("split")
s.close()
