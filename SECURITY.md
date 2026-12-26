# Security

Please report problems privately through GitHub's "Report a vulnerability" on this repository.

## Design

- The interface runs in a webview with **no file system, shell or network permission**. It can only
  call the listed commands (`src-tauri/build.rs`), under a strict content security policy.
- Files are shown, never executed: no raw HTML from a file is rendered, SVG only as an image,
  Markdown without links or remote pictures. Preview addresses carry a random per-run token.
- Video and audio are served to the webview by a small HTTP server that listens on `127.0.0.1`
  only, because WebKitGTK's media player cannot read the app's own protocol everywhere. It answers
  nothing without the token and serves only media files; the token travels unencrypted inside this
  computer.
- The window cannot be led to another page.
- The programs that read files for previews, thumbnails, text search and RAR (ffmpeg, poppler,
  LibreOffice, bsdtar) run in `bubblewrap` if it is installed and
  the system allows it: without network, with only the file
  in question, and with one scratch folder to write to. Without it they run as ordinary programs
  with a time limit, and LibreOffice is not used.
- Other programs are started with argument lists, never through a shell. Opening a program, a
  `.desktop` file, or a Windows or Java program asks first.
- Copies are written under a temporary name and put in place without overwriting; replacing removes
  the old file only once the new one is complete. Recursion never follows symbolic links, and
  deleting works through open folders, so swapping a folder for a link half way leads nowhere.
- Archive extraction refuses absolute paths and `..`, drops links that leave what was extracted, and
  stops at the free space. Previewing a file in an archive unpacks only that file, up to 1 GB.
- File dialogs of other programs: the window can only answer the question it was opened for, and the
  answer is checked against it. Nothing is sent before the person chooses.
- No passwords are stored. Network passwords are asked for and kept by your desktop.
- Nothing is sent anywhere except the update check to GitHub, which can be turned off.

## Updates

The app first checks a signed description of the release (version, date, expiry, file hashes), then
the download's own signature, then its hash. It refuses older or expired information and never goes
back a version. A package is handed to root through a pipe and checked once more there, so no file
of yours is trusted while the password is asked for. The signing key is kept off GitHub; CI only builds unsigned drafts.

Downloads are not signed with a distribution's or vendor's code-signing certificate, so packages
show as unsigned to the package manager.

## Limits

Simple Files runs as you and can do whatever you can to your files. It is not a sandbox against
other programs running as you.
