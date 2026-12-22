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
- Other programs are started with argument lists, never through a shell. Opening a program or a
  `.desktop` file asks first.
- Copies are written under a temporary name and put in place without overwriting; replacing removes
  the old file only once the new one is complete. Recursion never follows symbolic links.
- Archive extraction refuses absolute paths, `..`, links that leave the destination, and output
  larger than the free space.
- No passwords are stored. Network passwords are asked for and kept by your desktop.
- Nothing is sent anywhere except the update check to GitHub, which can be turned off.

## Updates

The app first checks a signed description of the release (version, date, expiry, file hashes), then
the download's own signature, then its hash. It refuses older or expired information and never goes
back a version. The signing key is kept off GitHub; CI only builds unsigned drafts.

Downloads are not signed with a distribution's or vendor's code-signing certificate, so packages
show as unsigned to the package manager.

## Limits

Simple Files runs as you and can do whatever you can to your files. It is not a sandbox against
other programs running as you.
