"""Another application for drag tests: `dnd.py target` prints what is dropped on it,
`dnd.py source FILE` offers FILE to be dragged. A plain window at x=1200."""
import sys
import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, Gio, Gtk

window = Gtk.Window(title="other application")
window.set_default_size(180, 400)
box = Gtk.EventBox()
box.add(Gtk.Label(label=sys.argv[1]))
window.add(box)


def received(_widget, context, _x, _y, data, _info, time):
    print("got", " ".join(data.get_uris()), flush=True)
    context.finish(True, False, time)


def offer(_widget, _context, data, _info, _time):
    data.set_uris([Gio.File.new_for_path(sys.argv[2]).get_uri()])


if sys.argv[1] == "target":
    box.drag_dest_set(Gtk.DestDefaults.ALL, [], Gdk.DragAction.COPY | Gdk.DragAction.MOVE)
    box.drag_dest_add_uri_targets()
    box.connect("drag-data-received", received)
else:
    box.drag_source_set(Gdk.ModifierType.BUTTON1_MASK, [], Gdk.DragAction.COPY)
    box.drag_source_add_uri_targets()
    box.connect("drag-data-get", offer)

window.show_all()
window.move(1200, 100)
print("ready", flush=True)
Gtk.main()
