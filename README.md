<div align="center">

<img src="assets/app.svg" width="128" alt="Sniparuste icon">

# Sniparuste for macOS

**Snip it. Pin it. Keep working.**

A tiny, fast screenshot and pin tool for the Mac, written in Rust.

![Platform](https://img.shields.io/badge/platform-macOS%2014%2B%20Apple%20silicon-1D2F4F)
![Rust](https://img.shields.io/badge/Rust-AppKit%20%2B%20Core%20Animation-E4672B)
![Size](https://img.shields.io/badge/program-about%201%20MB-EDB24A)

</div>

This is the Mac version of [Sniparuste for Windows](https://github.com/NullumNomen/sniparuste).
It is new: so far it has run on one Mac, with macOS 27 and a single display that is not Retina.

## Features

- 📐 **Snip** – drag an area, then resize, move or nudge it by the pixel.
- 🧲 **Snap** – windows, panels, buttons and anything else that looks like a box light up under the cursor. Click to take one, scroll for a larger or smaller one.
- ⚡ **Drag to pin** – hold <kbd>⌥</kbd> and drag to pin an area at once, or click to pin a whole window. <kbd>⌃</kbd> and <kbd>⌘</kbd> work too, or turn it off.
- 📌 **Pin** – float any snip above other windows. Zoom, fade, rotate, flip, invert.
- ✏️ **Annotate** – snips, and pins too with <kbd>Space</kbd>: shapes, arrows, pen, mosaic, smudge brush, text and numbered markers, with undo and redo.
- 🎨 **Pick colors** – a magnifier shows the pixel under the cursor; press <kbd>C</kbd> to copy its hex code.
- ↩️ **Restore** – pins return after a restart, right where they were. Closed one by mistake? Bring it back from the menu.
- 🧩 **Plugins** – add text recognition only if you want it. See [Plugins](#plugins).
- 🌐 **Two languages** – English and Simplified Chinese. Follows macOS, or choose one in Settings.

## Install

1. Download the latest dmg from the [Releases](https://github.com/NullumNomen/sniparuste-macos/releases) page,
   open it and drag **Sniparuste** to Applications.
2. Open it. The app is not notarized by Apple, so macOS refuses the first time. Go to
   **System Settings › Privacy & Security**, scroll down and choose **Open Anyway**.
3. It lives in the menu bar and asks for these permissions when they are first needed:

| Permission | What for |
| :-- | :-- |
| Screen Recording | Taking screenshots. Start Sniparuste again after allowing it. |
| Accessibility | Only for drag to pin, which has to see the mouse before other programs do. |

After an update macOS may ask for both again. If a permission is on but does not work, remove
Sniparuste from that list and add it again.

## Shortcuts

All global hotkeys can be changed in **Settings** from the menu bar icon. It tells you when two of
them clash or macOS uses one; it cannot always tell when another program does. <kbd>⌫</kbd> clears a hotkey
you don't need.

| Global | |
| :-- | :-- |
| <kbd>⌃</kbd> <kbd>⌥</kbd> <kbd>A</kbd> | Take a screenshot |
| <kbd>⌃</kbd> <kbd>⌥</kbd> <kbd>S</kbd> | Snip, pin and copy at once: drag an area or click a window |
| <kbd>⌃</kbd> <kbd>⌥</kbd> <kbd>V</kbd> | Pin the image or text on the clipboard. Press again to bring back closed pins, last one first; when there are none left, the pin blinks |
| Hold <kbd>⌥</kbd> and drag | Pin and copy the area (<kbd>Esc</kbd> cancels) |
| Hold <kbd>⌥</kbd> and click | Pin and copy the window under the cursor |

While drag to pin is on, other programs do not get <kbd>⌥</kbd>-drags, such as copying files in
the Finder. Choose another key in Settings if you need them.

<details open>
<summary><b>While snipping</b></summary>

| Key | Action |
| :-- | :-- |
| <kbd>T</kbd> | Pin |
| <kbd>Return</kbd> or double-click | Copy |
| <kbd>S</kbd> | Save as PNG |
| <kbd>1</kbd> – <kbd>6</kbd> | Shape, arrow, pen, mosaic, text, number |
| Click | Take the highlighted area |
| Scroll | Before selecting: highlight a larger or smaller area. With a tool: change its size |
| <kbd>⌘</kbd> <kbd>Z</kbd> / <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>Z</kbd> | Undo / redo |
| Arrow keys | Move the selection by one pixel |
| <kbd>⇧</kbd> + arrow keys | Resize the selection by one pixel |
| <kbd>⌘</kbd> <kbd>A</kbd> | Select the whole screen |
| <kbd>Esc</kbd> or right-click | Step back, then cancel |

</details>

<details>
<summary><b>On a pinned image</b></summary>

| Input | Action |
| :-- | :-- |
| <kbd>Space</kbd> | Annotate. <kbd>Space</kbd>, right-click or a click beside the pin keeps the drawing, <kbd>Esc</kbd> discards it |
| Drag | Move |
| Scroll or pinch | Zoom |
| <kbd>⌘</kbd> or <kbd>⌃</kbd> + scroll | Change opacity |
| <kbd>1</kbd> | Original size |
| <kbd>⌘</kbd> <kbd>C</kbd> / <kbd>⌘</kbd> <kbd>S</kbd> | Copy / save |
| <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>S</kbd> | Save as… |
| Double-click, <kbd>⌘</kbd> <kbd>W</kbd> or <kbd>Esc</kbd> | Close (can be restored) |
| <kbd>⇧</kbd> <kbd>Esc</kbd> | Close for good |
| Right-click | Menu |

</details>

> [!TIP]
> To hide passwords or ID numbers, drag a mosaic area over them at the largest size (scroll up).
> Text under fine mosaic can sometimes be reconstructed. The smudge brush suits faces and names; its soft edge lets a
> little of the original through, so brush well beyond what you want to hide.

## Plugins

A plugin gets the selected picture and returns text, which goes to the clipboard. It adds a
button to the snipping toolbar and an entry to the menu of pins. Plugins are collected in
[sniparuste-plugins](https://github.com/NullumNomen/sniparuste-plugins).

Put the folder of a plugin into the plugins folder, which **Settings › Manage plugins** opens.
There you also turn plugins on and off, or remove them.

<details>
<summary><b>Writing your own</b></summary>

Make a folder with your program and this `plugin.toml`:

```toml
api = 1
name = "My plugin"
name_zh = "我的插件"   # optional
run = "my-plugin"      # a program or script in the same folder, executable
category = "ocr"       # ocr, translate, upload or other; optional
os = "macos"           # windows, macos, or "windows, macos"; optional
timeout = 30           # seconds, optional
```

The program reads a PNG from standard input and writes UTF-8 text to standard output. Exit
code 0 copies the text; after any other code it is shown as an error. Up to eight plugins are loaded.

Plugins are ordinary programs, so install only those you trust.

</details>

## Build from source

You need [Rust](https://rustup.rs) and the Xcode command line tools.

```sh
cargo test
scripts/certificate.sh   # optional, once
scripts/bundle.sh
```

The result is `dist/Sniparuste.app`; `scripts/dmg.sh dist/Sniparuste.app Sniparuste.dmg` packs it. `certificate.sh` makes a signing certificate in a keychain
of its own. With it, the permissions survive a rebuild.

`sniparuste --selftest <folder>` checks the program on the real screen for about ten seconds.
The pictures it writes show your screen.

## Memory

Measured on one Mac with a screen of 1920 × 1080, in megabytes, as Activity Monitor shows it.
Larger and Retina screens need more, as the screenshot itself takes 4 bytes per pixel.

| | |
| :-- | --: |
| Waiting in the menu bar | 12 |
| While you select an area | about 24 |
| While you draw in an area of 800 × 600 | about 28 |

The screenshot is dropped as soon as you are done. A pin takes 4 bytes per pixel of its picture
for the program and as much again for showing it; closed ones are kept compressed.

## Files

| What | Where |
| :-- | :-- |
| Log | `~/Library/Logs/Sniparuste/sniparuste.log` |
| Screenshots | `~/Pictures/Sniparuste`, unless changed in Settings |
| Settings, plugins | `~/Library/Application Support/Sniparuste` |
| Pins on screen | `pins` in the same folder, unencrypted; deleted when you close the pin or turn restoring off |

Sniparuste makes no network connections. For drag to pin it watches only the chosen modifier,
and the mouse and <kbd>Esc</kbd> only while that is held. Nothing is recorded.

## License

[MIT](LICENSE)

---

<sub>Sniparuste is an independent project with its own code and artwork. It is not affiliated with or endorsed by Snipaste.</sub>
