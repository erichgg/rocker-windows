# Dock credits

The dock incorporates code from [PixelPerch at commit `0137615`](https://github.com/Rover1218/PixelPerch/tree/0137615).

| Rocker source | PixelPerch source | Adaptation |
|---|---|---|
| [src/count.rs](src/count.rs) | `src/taskbar/tasks.rs` | Window facts and rules for which windows appear in the dock |
| [src/list.rs](src/list.rs) | `src/taskbar/tasks.rs`, `src/taskbar/winwatch.rs` | Shell message table and per-window refresh |
| [src/group.rs](src/group.rs) | `src/taskbar/tasks.rs` | Matching pins, recognizing web apps, grouping windows, and test cases |
| [src/cover.rs](src/cover.rs) | `src/taskbar/hide.rs`, `src/monitors.rs` | Full-screen detection and test cases |
| [src/bar.rs](src/bar.rs) | `src/taskbar/appbar.rs` | Skipping repeated app bar updates |
| [src/pins.rs](src/pins.rs) | `src/taskbar/pins.rs` | Reading Windows pins and shortcut details, and test cases |
| [src/watch.rs](src/watch.rs) | `src/taskbar/winwatch.rs`, `src/taskbar/tuck.rs` | Window state and shell notifications |

```text
MIT License

Copyright (c) 2026 Rover1218

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
