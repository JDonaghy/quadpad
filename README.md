# quadpad

A Notepad-style text editor built on [quadraui](https://github.com/JDonaghy/quadraui)
and its editor crates (`quadraui-edit`, `quadraui-vim`, `quadraui-text`,
`quadraui-editor`). It runs as a native window on Linux, macOS and Windows.

quadpad is first a test of the editor-crate rework: it exercises the same engine
layers that vimcode will eventually move onto, and every gap it finds becomes a
quadraui issue. It is meant to grow into a real daily editor, but it will never
become an IDE.

## What it does

- **Multiple tabs, and split editor groups.** Drag a tab to an edge to split, as in VS Code.
- **Remembers everything.** Scratchpads and open files come back after a restart or
  a reboot. quadpad is not folder-aware: it always opens with its last buffers,
  wherever you start it.
- **Files.** `quadpad file.txt` adds that file to the open buffers. A buffer leaves
  the list only when you close it.
- **Markdown preview**, side by side in the same window.
- **VS Code-style editing by default**, with a Vim mode as a setting.
- **Line endings and encodings.** CRLF, LF and lone CR render correctly (no blank
  lines), mixed files keep each line's ending on save, and the status bar shows
  the active buffer's line ending and encoding. Text is UTF-8, with Notepad's BOM
  handling. Binary files are refused with a clear message.

## Where your text is stored

Scratchpads are saved as **plain text files** in the per-user application data
directory (`~/.local/share/quadpad`, `~/Library/Application Support/quadpad`,
`%APPDATA%\quadpad`). Anything you type into a scratchpad is on disk in
the clear until you close that tab. Do not paste secrets into it.

## Installing on Ubuntu 24.04 (including WSL2)

Each push to `main` publishes a [GitHub Release](https://github.com/JDonaghy/quadpad/releases)
with a `.deb` built on `ubuntu-24.04`. Every pull request also builds one, attached
to that PR's workflow run as a downloadable artifact, so a build can be tried
before it's released.

```sh
curl -LO https://github.com/JDonaghy/quadpad/releases/latest/download/quadpad_<version>-1_amd64.deb
sudo apt install ./quadpad_<version>-1_amd64.deb
```

`apt install` (not `dpkg -i`) pulls in GTK4 and its other runtime libraries
automatically. Run `quadpad --version` afterwards to confirm the install and see
which quadraui revision it was built against.

**Under WSL2 (WSLg, Windows 11 or an updated Windows 10):** install the `.deb`
the same way inside your WSL2 Ubuntu 24.04 distro, then run `quadpad` from that
distro's shell — WSLg forwards the GTK4 window to your Windows desktop with no
extra setup. This is the first platform quadpad is meant to be actually used on;
everything else is still being exercised. Not yet known to work there:
- GPU-accelerated rendering (WSLg's software/virtio-GPU path is what's been
  tried; a dedicated-GPU passthrough setup is untested).
- The single-instance behaviour that hands a second `quadpad file.txt` launch to
  the already-running window — untested under WSLg's X/Wayland forwarding.
- Clipboard interop with Windows applications outside of WSLg's own forwarding.

## Status

Early. See the open issues for what exists and what is planned.

## Licence

MIT. See [LICENSE](LICENSE).
