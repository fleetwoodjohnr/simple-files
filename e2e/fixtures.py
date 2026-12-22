"""Fills a throwaway home folder with files to work on."""
import os, subprocess, sys, zipfile

home = sys.argv[1]


def path(*parts):
    p = os.path.join(home, *parts)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    return p


def write(rel, text):
    with open(path(rel), "w") as f:
        f.write(text)


def ffmpeg(rel, *args):
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", *args, "-y", path(rel)], check=False)


for folder in ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"]:
    os.makedirs(os.path.join(home, folder), exist_ok=True)
# The desktop's own names for them, so the sidebar lists them.
write(".config/user-dirs.dirs", "".join(
    f'XDG_{k}_DIR="$HOME/{v}"\n' for k, v in [("DESKTOP", "Desktop"), ("DOCUMENTS", "Documents"), ("DOWNLOAD", "Downloads"),
                                              ("PICTURES", "Pictures"), ("MUSIC", "Music"), ("VIDEOS", "Videos")]))
write("Documents/notes.md", "# Notes\n\nA **bold** idea.\n\n- one\n- two\n")
write("Documents/Reports/q3.txt", "Quarterly report\nThe secret word is pineapple.\n")
write("Documents/Reports/main.rs", 'fn main() {\n    // hello\n    println!("hi {}", 42);\n}\n')
write("Downloads/alpha.txt", "alpha\n")
write("Downloads/beta.txt", "beta\n")
write("Downloads/.hidden", "h\n")
with zipfile.ZipFile(path("Documents/reports.zip"), "w") as z:
    z.write(path("Documents/Reports/q3.txt"), "Reports/q3.txt")
    z.write(path("Documents/Reports/main.rs"), "Reports/main.rs")
ffmpeg("Pictures/card.png", "-f", "lavfi", "-i", "testsrc=s=800x600", "-frames:v", "1")
ffmpeg("Pictures/mandel.jpg", "-f", "lavfi", "-i", "mandelbrot=s=800x600", "-frames:v", "1")
ffmpeg("Videos/clip.webm", "-f", "lavfi", "-i", "testsrc=d=3:s=320x240:r=15", "-c:v", "libvpx", "-b:v", "200k")
ffmpeg("Videos/clip.mp4", "-f", "lavfi", "-i", "testsrc=d=6:s=640x360:r=30", "-f", "lavfi", "-i", "sine=d=6", "-pix_fmt", "yuv420p", "-c:a", "aac")
ffmpeg("Music/tone.ogg", "-f", "lavfi", "-i", "sine=d=3")
with zipfile.ZipFile(path("Documents/letter.docx"), "w") as z:
    z.writestr("word/document.xml", "<w:document><w:p><w:t>Dear reader,</w:t></w:p><w:p><w:t>Fish &amp; chips.</w:t></w:p></w:document>")


def pdf(rel, line):
    """A one-page PDF written by hand."""
    stream = f"BT /F1 28 Tf 60 720 Td ({line}) Tj ET".encode()
    objects = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
               b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
               b"<</Length %d>>stream\n%s\nendstream" % (len(stream), stream),
               b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
    out, offsets = bytearray(b"%PDF-1.4\n"), []
    for n, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj%s endobj\n" % (n, body)
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    for o in offsets:
        out += b"%010d 00000 n \n" % o
    out += b"trailer<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, xref)
    with open(path(rel), "wb") as f:
        f.write(out)


pdf("Documents/q3.pdf", "Quarterly report")
