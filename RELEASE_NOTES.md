Simple Files can now be the file manager for your whole desktop: folders, "Show in folder", and the
Open and Save dialogs of other apps. Turn it on in Settings → Files. This release also fixes the
security problems found in a review of the whole app; see the
[changelog](https://github.com/fleetwoodjohnr/simple-files/blob/main/CHANGELOG.md).

See the [README](https://github.com/fleetwoodjohnr/simple-files#install) for which file to download.

Known limits:

- The Open and Save dialogs need the `.deb`, `.rpm` or Arch package and `xdg-desktop-portal` 1.18.
- The AppImage does not play H.264 or AAC (most MP4 files); the other packages use your system's codecs.
- SFTP was tested only as far as the password prompt. SMB was not tested. WebDAV and FTP were.
- All testing so far was on a virtual X11 display. Wayland, and resizing the window by its edges,
  have not been tried on a real desktop.

The aarch64 builds are produced by CI and have not been tried on real hardware.
