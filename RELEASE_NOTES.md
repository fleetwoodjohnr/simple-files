The first release of Simple Files, a file manager for Linux with tabs, split view, search,
previews, archives and network folders.

See the [README](https://github.com/fleetwoodjohnr/simple-files#install) for which file to download.

Known limits:

- The AppImage does not play H.264 or AAC (most MP4 files); the other packages use your system's codecs.
- SFTP was tested only as far as the password prompt. SMB was not tested. WebDAV and FTP were.
- All testing so far was on a virtual X11 display. Wayland, and resizing the window by its edges,
  have not been tried on a real desktop.

The aarch64 builds are produced by CI and have not been tried on real hardware.
