# What was borrowed, and its licenses

No file was copied. Three ideas in `src/device.rs` were rewritten in Rust from these two:

- **OpenWhispr**, `resources/windows-mic-listener.c` (github.com/OpenWhispr/openwhispr): use the session Windows hands over when a program opens a microphone, and ask to hear about changes before reading the state.
- **MicMute**, `AudioManager.cs` (github.com/itsnateai/MicMute): only pass on a real change of mute, and try a write once more with a fresh handle.

In `src/extras`, four more from MicMute were rewritten in Rust: which keys may be a shortcut (`Config.cs`), making the sounds in code (`Tones.cs`), one press seen in two ways counting once (`HotkeyWatch.cs`), and push to talk by looking at the key (`TrayApp.cs`). From **silence** (Apache-2.0, github.com/vertopolkaLF/silence) only an idea came, and no code: a mute that fails has a sign and a sound of its own.

The microphone shapes follow Lucide's (ISC license), like the other icons in Rocker.

## MIT License, for both

Copyright (c) 2024 OpenWhispr Team

Copyright (c) 2026 itsnateai

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
