# Simple Files

A fast, private file manager for Linux, part of the Simple Suite. Tabs like Windows 11 Explorer,
split view, search across the whole computer, previews, archives and network folders. No account,
cloud service or telemetry.

![Simple Files](docs/files.png)

## What it does

- **Tabs** in the title bar: drag to reorder, drag down to make a new window, reopen closed tabs,
  restore them next time.
- **Four views** (details, list, icons, columns) with sorting, grouping and a view per folder.
- **File operations** with a queue, pause and cancel, a conflict dialog, undo and redo, the desktop
  trash, batch rename, permissions.
- **Search** as you type, inside subfolders (also inside files), or the whole computer from a local
  name index.
- **Split view** with copy and move between panes, synchronised browsing and folder comparison.
- **Previews** (Space): pictures, code, Markdown, PDF, video, audio and office documents.
- **Archives**: browse zip, tar and 7z like folders, extract, create.
- **Network folders**: SMB, SFTP, FTP and WebDAV through the desktop's GVfs.
- **For your whole desktop**, if you want: folders, "Show in folder" and the Open and Save dialogs
  of other apps.
- **Updates** from this repository's releases, signed and checked.

![Split view](docs/split.png)

## Install

Download from [the latest release](https://github.com/fleetwoodjohnr/simple-files/releases/latest).

| Your system | File | Updates |
|---|---|---|
| Any distro with glibc 2.35+ | `.AppImage` (make it executable, run it) | installs itself |
| Debian, Ubuntu, Mint | `.deb` | downloads, then asks for your password |
| Fedora, openSUSE | `.rpm` | downloads, then asks for your password |
| Arch | `.pkg.tar.zst`, `sudo pacman -U` | tells you |
| Anything else (Alpine, NixOS, older releases) | `.flatpak` | tells you |

x86_64 and aarch64 (Arch and Flatpak: x86_64). The aarch64 builds are made by CI and have not been
tried on real hardware.

Optional programs add features: `gvfs` and `gvfs-fuse` (network folders), `ffmpeg` and
`poppler-utils` (video and PDF thumbnails), `bsdtar` (RAR), LibreOffice with `bubblewrap` (formatted
document previews), GStreamer plugins (more video and audio formats; not used by the AppImage).
With `bubblewrap` all of these programs run shut off from your other files and the network.

The AppImage carries its own free codecs: WebM, Ogg, MP3 and FLAC play, but H.264 and AAC (most
MP4 files) don't. The `.deb`, `.rpm` and Arch packages use your system's codecs.

In the Flatpak, "Open with" goes through the desktop's portal and "File system" is the sandbox's
own root; your files are at their usual places.

## Make it your default file manager

Settings → Files → **Default file manager**. One switch, which also puts everything back:

| Other apps' | `.deb`, `.rpm`, Arch | AppImage | Flatpak |
|---|---|---|---|
| folders | yes | yes | in your system's settings |
| "Show in folder" | yes | yes | no |
| Open and Save dialogs | yes | no | no |

The dialogs go through the desktop portal, so they need `xdg-desktop-portal` 1.18 or later (Ubuntu
24.04, Fedora 40). Apps that draw a file dialog of their own, instead of asking the desktop, keep
it. Switching restarts the portal, which ends screen sharing. If you uninstall Simple Files, your
desktop's own file manager takes over again.

## Verify a download

Every release has `SHA256SUMS`, signed with the key in
[`src-tauri/update-keys/active.pub`](src-tauri/update-keys/active.pub):

```sh
base64 -d src-tauri/update-keys/active.pub > release.pub
minisign -Vm SHA256SUMS -p release.pub
sha256sum --check --ignore-missing SHA256SUMS
```

## Keyboard

| Keys | Action |
|---|---|
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | new, close, reopen tab |
| Ctrl+Tab, Ctrl+1…9 | switch tab |
| Alt+←/→/↑ | back, forward, up |
| Ctrl+L | type a location |
| Ctrl+F | search |
| F2, Del, Shift+Del | rename, trash, delete for good |
| Ctrl+C, X, V, Z, Y | copy, cut, paste, undo, redo |
| Ctrl+Shift+N | new folder |
| Space | preview |
| F3, F6, Alt+C, Alt+M | split view, other pane, copy there, move there |
| Ctrl+H | hidden files |
| Ctrl+Shift+P | every command |

## Building

See [BUILD.md](BUILD.md). Security design: [SECURITY.md](SECURITY.md).

Ideas and shortcuts were inspired by [Arke](https://github.com/Koimsurai/Arke); no code is shared.

MIT or Apache-2.0, at your choice.
