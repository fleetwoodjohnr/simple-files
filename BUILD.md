# Building Simple Files

Needs Rust 1.93+, Node 24, and the WebKitGTK 4.1 development packages
(`webkit2gtk4.1-devel librsvg2-devel` on Fedora, `libwebkit2gtk-4.1-dev librsvg2-dev` on Ubuntu).

```sh
npm ci
npm run tauri dev                    # run from source
npm run tauri build                  # AppImage, deb, rpm
```

On Fedora, set `OPENSSL_NO_VENDOR=1` (and `NO_STRIP=true` for the AppImage).

Layout: `crates/core` holds all file logic and is tested without a window; `src-tauri` is the thin
layer of commands; `src` is the interface.

## Tests

```sh
cargo test --workspace
npm test
e2e/run.sh e2e/smoke.py              # the real app in a virtual display, throwaway home
e2e/run.sh e2e/drag.py               # drag and drop with another application
scripts/update-rehearsal.sh          # a real self-update with a throwaway key
```

The end-to-end runs need `tauri-driver` 2.x (`cargo install tauri-driver --version '^2'`),
`WebKitWebDriver`, `Xvfb`, `dbus-run-session`, `ffmpeg`, `zip` and PyGObject.

## Releasing

1. Set the version in `package.json`, `Cargo.toml` and `src-tauri/tauri.conf.json`; write
   `RELEASE_NOTES.md` and `CHANGELOG.md`.
2. Tag `vX.Y.Z` and push the tag. CI builds everything and leaves a draft release.
3. On the computer with the release key: `scripts/sign-release.sh vX.Y.Z`. It checks that every file
   was built by this repository from that tag, signs, and publishes.

Release information expires after 180 days; `scripts/sign-release.sh --refresh vX.Y.Z` renews it.
