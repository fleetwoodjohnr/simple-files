# Changelog

## 0.2.0

New:

- One switch in Settings makes Simple Files the file manager for the whole desktop: folders, "Show
  in folder", and the Open and Save dialogs of other apps. The same switch puts everything back.
- `simple-files <file>` shows the file selected in its folder.

Security:

- An update package can no longer be swapped by another program while the password is asked for.
- Programs that read files for previews, thumbnails, text search and RAR run in a sandbox
  (`bubblewrap`) without network or your other files. Formatted previews of office documents now
  need it.
- Permanent delete, and moves between disks, can no longer be redirected by swapping a folder for a
  link half way.
- Links in an archive that would point outside once extracted are dropped. A file that is only a link
  comes out as the file it stands for.
- Previewing a file in an archive no longer unpacks the whole archive. RAR can be cancelled and stops
  at the free space. Archives with absurdly long names or too many of them are refused.
- One bad file can no longer end the app while it copies something else.
- Windows and Java programs also ask "Run this program?".
- Files opened from archives are removed at exit and are not readable by others.
- The window refuses to load any other page; playlists disguised as videos are not played.

## 0.1.0

First release.
