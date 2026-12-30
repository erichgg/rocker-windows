# Rocker Map

Open **Rocker Map** from Start. Choose **Add folder** or press **Ctrl+O**, then pick a project on this PC. The same folder appears in [Library](app/src/library/README.md). Use **Folders** to stop showing a project. Its files stay on disk.

Drag the map to move around. Scroll to zoom. Use **View** when you want to jump to a project, inspect a chat, or read a file. Chat activity depends on which local tools you use. You can add a project without a chat history.

In Library, press **Ctrl+K** to find a passage in Markdown, plain text, or saved HTML. In [Roadmap](app/src/roadmap/README.md), press **Ctrl+N** to put a task or event on your calendar. Your plans stay on this PC.

## Start on a particular page

| Windows shortcut | Command |
| --- | --- |
| Rocker Map | `"Rocker Map.exe"` |
| Rocker Library | `"Rocker Map.exe" --library` |
| Rocker Roadmap | `"Rocker Map.exe" --roadmap` |
| Rocker Calendar | `"Rocker Map.exe" --calendar` |

A fresh calendar is empty. Rocker never imports appointments from a connected account. The four shortcuts share one window. The app saves its view and local plans in `%LOCALAPPDATA%\Rocker Map`.

## Build

From this directory on Windows with the MSVC Rust toolchain and Windows SDK installed, run `cargo build --locked --release --bin pc-map`. The standalone executable is `target\release\pc-map.exe`. The [Rocker build](../README.md#build-and-install-from-source) places it beside the desktop tools as `Rocker Map.exe`.

The renderer uses DirectX 12 or Vulkan. The app uses Windows fonts. The source includes [Loupe](LOUPE-LICENSE), [Templum](app/src/templum/LICENSE), and [Lucide icons](app/ui/library-icons.slint).
