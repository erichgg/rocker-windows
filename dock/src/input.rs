use std::io::Write;

use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LWIN};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};

use crate::actions::{self, Action, Open, Press};
use crate::popup::{Card, Popup, Row};
use super::*;

pub(super) const HOVER: usize = 10;
pub(super) const CARD_LEAVE: usize = 11;
pub(super) const WM_CARD_PRESS: u32 = WM_APP + 27;

pub(super) fn mouse_delay() -> u32 {
    let mut ms = 400;
    // Safety: asks Windows for one number and writes it to a u32.
    unsafe { let _ = SystemParametersInfoW(SPI_GETMOUSEHOVERTIME, 0, Some((&mut ms as *mut u32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); }
    ms
}

impl Dock {
    // The dock never takes keyboard focus. As on the tray icon, listen
    // only over Sound, and check the real target again on delivery.
    pub(super) fn listen_sound(&mut self, on: bool) {
        use windows::Win32::UI::Input::*;
        if on == self.sound_listening || self.options.made_up.is_some() { return; }
        let mouse = RAWINPUTDEVICE {
            usUsagePage: 1, usUsage: 2,
            dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            hwndTarget: if on { self.heart } else { HWND::default() },
        };
        // Safety: this process owns the receiving window and the registration.
        if unsafe { RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32) }.is_ok() {
            self.sound_listening = on;
        }
    }

    pub(super) fn sound_raw(&mut self, value: LPARAM) {
        use windows::Win32::UI::Input::*;
        if !self.sound_listening { return; }
        let mut pt = POINT::default();
        // Safety: Windows provides a message-scoped input handle. Only
        // the mouse wheel field is used, after checking the input type.
        unsafe {
            if GetCursorPos(&mut pt).is_err() || !self.over_sound(WindowFromPoint(pt), pt.x, pt.y) {
                self.stop_sound();
                return;
            }
            let mut raw = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            if GetRawInputData(HRAWINPUT(value.0 as _), RID_INPUT, Some((&raw mut raw).cast()),
                &mut size, size_of::<RAWINPUTHEADER>() as u32) == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
                return;
            }
            let mouse = raw.data.mouse.Anonymous.Anonymous;
            if mouse.usButtonFlags as u32 & RI_MOUSE_WHEEL != 0 {
                self.turn_sound(mouse.usButtonData as i16);
            }
        }
    }

    pub(super) fn over_sound(&self, window: HWND, x: i32, y: i32) -> bool {
        self.handed_over && self.shown.which(window.0 as isize) == Some(show::Which::Status)
            && self.shown.laid().and_then(|l| l.cell_at(x, y)).is_some_and(|c| c.id == CellId::Sound)
    }

    pub(super) fn turn_sound(&mut self, delta: i16) {
        if self.foreground_full() { return self.stop_sound(); }
        let turned = self.sound_delta + i32::from(delta);
        self.sound_delta = turned % 120;
        for _ in 0..(turned / 120).abs().min(10) {
            self.host(if turned > 0 { host::LOUDER } else { host::QUIETER });
        }
    }

    pub(super) fn stop_sound(&mut self) {
        self.listen_sound(false);
        self.sound_delta = 0;
    }

    pub(super) fn status_message(&mut self, source: isize, buffer: LPARAM) -> bool {
        use windows::Win32::System::DataExchange::COPYDATASTRUCT;
        let mut pid = 0;
        if self.options.host.is_none_or(|host| host.window != source || {
            // Safety: the source is a window number and the output is a u32 owned by this call.
            unsafe { GetWindowThreadProcessId(HWND(source as *mut _), Some(&mut pid)); }
            host.pid != pid
        }) || buffer.0 == 0 {
            return false;
        }
        // Safety: Windows marshals WM_COPYDATA and holds this buffer for the duration of the call.
        let (data, tag) = unsafe {
            let copy = &*(buffer.0 as *const COPYDATASTRUCT);
            if copy.lpData.is_null() || copy.cbData == 0 || copy.cbData > 8192 { return false; }
            (std::slice::from_raw_parts(copy.lpData as *const u8, copy.cbData as usize), copy.dwData)
        };
        if tag != host::STATUS_DATA { return false; }
        let Ok(status) = serde_json::from_slice::<serde_json::Value>(data) else { return false };
        let text = |key| status.get(key).and_then(serde_json::Value::as_str).unwrap_or("");
        match text("kind") {
            "mic" => {
                self.view.status.mic = match text("mode") {
                    "live" => {
                        let program = text("program");
                        let size = (22.0 * self.view.scale).round() as u32;
                        let face = if program.is_empty() { Face::Blank } else { self.icons.get(program, size).map_or(Face::Blank, Face::Real) };
                        Mic::Listening { app: text("app").into(), face, more: status["more"].as_u64().unwrap_or(0) as usize }
                    }
                    "quiet" => Mic::Quiet,
                    "muted" => Mic::Muted,
                    _ => Mic::Unknown,
                };
            }
            "sound" => {
                self.view.status.sound_words = text("title").into();
                self.view.status.sound_muted = status["muted"].as_bool().unwrap_or(false);
            }
            "network" => {
                self.view.status.net_words = text("title").into();
                self.view.status.net = match text("type") { "wired" => Net::Wired, "wifi" => Net::Wifi, _ => Net::None };
            }
            _ => return false,
        }
        if self.shown.is_up() { self.draw(); }
        true
    }

    pub(super) fn press(&mut self, cell: CellId, how: Press) {
        if self.foreground_full() { return; }
        self.timer(HOVER, None);
        if let Some(action) = actions::pressed(cell, how, &self.view.apps) {
            self.open_action(cell, action);
        }
    }

    pub(super) fn start_open(&mut self, open: bool) {
        if self.view.start_open == open {
            return;
        }
        self.view.start_open = open;
        self.event(Event::Start(open));
        if self.shown.is_up() {
            self.draw();
        }
    }

    fn open_action(&mut self, cell: CellId, action: Open) {
        self.close_card();
        let Some(anchor) = self.anchor(cell) else { return };
        let (title, rows, previews) = match action {
            Open::Act(action) => return self.act(action),
            Open::AppMenu(key) => {
                let Some(app) = self.view.apps.iter().find(|a| a.key == key) else { return };
                let mut rows = vec![Row::new("new", "New window", Some(Action::Launch(key.clone())))];
                if self.options.data.is_some() || self.sandboxed() {
                    let name = if app.pinned { "Unpin from Rocker’s taskbar" } else { "Pin to Rocker’s taskbar" };
                    rows.push(Row::new("pin", name, Some(Action::Pin(key.clone()))));
                }
                if app.open() {
                    rows.push(Row::new("close", "Close its windows", Some(Action::CloseAll(key))));
                }
                (String::new(), rows, false)
            }
            Open::DockMenu => {
                let always = self.wants_always();
                (String::new(), vec![
                    Row::new("running-now", "Running now", Some(Action::RunningNow)),
                    Row::new(if always { "always-on" } else { "always" }, "Keep visible with maximized windows", Some(Action::Always)),
                    Row::new("windows", "Rocker’s taskbar", Some(Action::UseWindows)),
                ], false)
            }
            Open::TrayMenu => {
                if !self.ask_watcher(host::PEEK) { self.peek_failed(); }
                return;
            }
            Open::Windows(key) => {
                let Some(app) = self.view.apps.iter().find(|a| a.key == key) else { return };
                (title(app), window_rows(app, self.options.made_up.is_none()), true)
            }
            Open::Overflow => {
                let Some(laid) = self.shown.laid() else { return };
                let rows = laid.more.iter().filter_map(|i| self.view.apps.get(*i)).map(|app| {
                    let mut row = Row::new(&format!("app:{}", app.key), &app.name, Some(Action::Pick(app.key.clone())));
                    row.face = Some(app.face.clone());
                    row.wants = app.wants;
                    row
                }).collect();
                ("Open apps".into(), rows, false)
            }
        };
        self.show_card(Card { title, rows, previews, anchor, active: true });
    }

    fn anchor(&self, cell: CellId) -> Option<Rect> {
        let laid = self.shown.laid()?;
        let at = laid.cell(cell).map(|c| c.at)?;
        let top = if matches!(cell, CellId::Mic | CellId::Network | CellId::Sound | CellId::Bell | CellId::Clock | CellId::Arrow) { laid.status.at.y } else { laid.apps.at.y };
        Some(Rect { y: top + self.down, ..at })
    }

    pub(super) fn hover_card(&mut self) {
        self.timer(HOVER, None);
        let Some(cell) = self.view.pointer else { return };
        if self.popup.as_ref().is_some_and(|p| p.card.active) {
            return;
        }
        let Some(anchor) = self.anchor(cell) else { return };
        let Some(laid) = self.shown.laid() else { return };
        let Some(laid_cell) = laid.cell(cell) else { return };
        let (title, rows, previews) = match cell {
            CellId::App(i) => {
                let Some(app) = self.view.apps.get(i) else { return };
                (title(app), window_rows(app, self.options.made_up.is_none()), true)
            }
            CellId::Mic | CellId::Network | CellId::Sound | CellId::Clock => (laid_cell.name.clone(), Vec::new(), false),
            _ => return self.close_card(),
        };
        self.show_card(Card { title, rows, previews, anchor, active: false });
    }

    fn show_card(&mut self, card: Card) {
        self.close_card();
        if self.foreground_full() { return; }
        self.popup = Popup::open(&class(), card);
        self.draw_card();
        if let Some(card) = &self.popup {
            card.show();
        }
    }

    pub(super) fn close_card(&mut self) {
        self.timer(CARD_LEAVE, None);
        self.popup = None;
    }

    pub(super) fn draw_card(&mut self) {
        let Some(card) = &mut self.popup else { return };
        let (heart, window) = (self.heart.0 as isize, card.glass.0);
        card.draw(&self.view, self.screen, &self.shown.words, Rc::new(move |id| {
            // Safety: callback only posts a message to our process.
            unsafe { let _ = PostMessageW(Some(HWND(heart as *mut _)), WM_CARD_PRESS, WPARAM(id as usize), LPARAM(window)); }
        }));
    }

    pub(super) fn is_popup(&self, window: HWND) -> bool {
        self.popup.as_ref().is_some_and(|card| card.glass.hwnd() == window)
    }

    pub(super) fn popup_key(&mut self, key: usize) {
        match key as u32 {
            0x1b => self.close_card(),
            0x26 | 0x25 => { if let Some(popup) = &mut self.popup { popup.step(-1); } self.draw_card(); }
            0x28 | 0x27 | 0x09 => { if let Some(popup) = &mut self.popup { popup.step(1); } self.draw_card(); }
            0x0d | 0x20 | 0x2e => {
                if let Some(action) = self.popup.as_ref().and_then(|p| p.chosen(key == 0x2e)) {
                    self.act(action);
                }
            }
            _ => {}
        }
    }

    fn sandboxed(&self) -> bool {
        self.options.made_up.is_some() || std::env::var_os("ROCKER_DOCK_FRAME_EVENT").is_some()
    }

    pub(super) fn act(&mut self, action: Action) {
        self.close_card();
        if self.foreground_full() { return; }
        if let Action::Pick(key) = &action {
            let Some(app) = self.view.apps.iter().find(|a| &a.key == key) else { return };
            let open = match app.windows.as_slice() {
                [] => Open::Act(Action::Launch(key.clone())),
                [one] => Open::Act(Action::Focus(key.clone(), one.id, true)),
                _ => Open::Windows(key.clone()),
            };
            return self.open_action(CellId::More, open);
        }
        if self.sandboxed() {
            log(|| format!("fake action: {}", match action {
                Action::Start => "start", Action::Mic => "mic", Action::Sound => "sound",
                Action::Network => "network", Action::Notifications => "notifications", Action::RunningNow => "running-now",
                Action::UseWindows => "windows-taskbar", Action::Always => "always", Action::Launch(_) => "launch",
                Action::Pin(_) => "pin", Action::CloseAll(_) => "close-all", Action::Focus(..) => "focus",
                Action::Close(..) => "close", Action::Pick(_) => unreachable!(),
            }));
            if action == Action::Start {
                if !self.host(super::host::START) {
                    self.start_open(!self.view.start_open);
                }
            } else if cfg!(not(feature = "released")) && matches!(action, Action::Sound | Action::Mic)
                && std::env::var_os("ROCKER_FAKE_SHELL").is_some() {
                self.host(if action == Action::Mic { host::MIC } else { host::VOLUME });
            } else if action == Action::RunningNow && cfg!(not(feature = "released")) && std::env::var_os("ROCKER_FAKE_SHELL").is_some() {
                self.host(host::RUNNING_NOW);
            } else if action == Action::UseWindows {
                self.host(super::host::USE_WINDOWS);
            } else if action == Action::Always && self.options.host.is_some() {
                self.host(if self.wants_always() { host::ALWAYS_OFF } else { host::ALWAYS_ON });
            }
            return;
        }
        if matches!(action, Action::Start | Action::Mic | Action::Sound | Action::RunningNow) && let Some(host) = self.options.host {
            // Pass the foreground right only for an explicit panel press.
            unsafe { let _ = AllowSetForegroundWindow(host.pid); }
        }
        let ok = match action {
            Action::Start => self.host(super::host::START),
            Action::Mic => self.host(super::host::MIC),
            Action::Sound => self.host(super::host::VOLUME),
            Action::Network => windows_panel(b'A'),
            Action::Notifications => windows_panel(b'N'),
            Action::RunningNow => self.host(host::RUNNING_NOW),
            Action::UseWindows => {
                if !self.host(super::host::USE_WINDOWS) {
                    if let Some(data) = &self.options.data
                        && let Err(e) = write_setting(data, "enabled", false)
                    {
                        log(|| format!("couldn't save Rocker's taskbar setting: {e}"));
                    }
                    // Safety: closes the dock's own loop.
                    unsafe { PostQuitMessage(0); }
                }
                true
            }
            Action::Always => self.change_always(),
            Action::Launch(key) => self.pin(&key).is_some_and(|pin| launch(pin.open.clone(), self.heart)),
            Action::Pin(key) => self.toggle_pin(&key),
            Action::Focus(key, id, toggle) => self.window_for(&key, id).is_some_and(|hwnd| focus(hwnd, toggle)),
            Action::Close(key, id) => self.window_for(&key, id).is_some_and(close),
            Action::CloseAll(key) => self.view.apps.iter().find(|a| a.key == key).is_some_and(|app| {
                let mut ok = true;
                for window in &app.windows {
                    ok &= self.window_for(&key, window.id).is_some_and(close);
                }
                ok
            }),
            Action::Pick(_) => unreachable!(),
        };
        if !ok {
            self.action_failed();
        }
    }

    pub(super) fn switch_error(&mut self, reason: usize) {
        if self.foreground_full() { return; }
        self.open_action(CellId::Start, Open::DockMenu);
        if let Some(card) = &mut self.popup {
            card.switch_error = Some(match reason {
                host::SHOW_VISIBILITY_ERROR => (1, "Couldn’t save this setting. Try again."),
                host::SHOW_SAVE_ERROR => (2, "Couldn’t save. Press Ctrl+Alt+D to switch back."),
                _ => (2, "Windows hasn’t switched back. Try again."),
            });
            self.draw_card();
        }
    }

    pub(super) fn peek_failed(&mut self) {
        self.failure_at(Some(CellId::Arrow));
        self.timer(CARD_LEAVE, Some(3000));
    }

    pub(super) fn action_failed(&mut self) {
        self.failure_at(self.view.pointer);
    }

    fn failure_at(&mut self, cell: Option<CellId>) {
        log(|| "taskbar action did not complete".into());
        if let Some(anchor) = cell.and_then(|cell| self.anchor(cell)) {
            self.show_card(Card { title: "Couldn’t complete that action".into(), rows: Vec::new(), previews: false, active: false, anchor });
        }
    }

    fn change_always(&mut self) -> bool {
        let Some(live) = &self.live else { return false };
        let always = !live.always;
        if self.options.host.is_some() {
            return self.host(if always { host::ALWAYS_ON } else { host::ALWAYS_OFF });
        }
        if let Some(data) = &self.options.data
            && write_setting(data, "always", always).is_err()
        {
            return false;
        }
        self.apply_always(always);
        true
    }

    fn wants_always(&self) -> bool {
        self.live.as_ref().map_or_else(|| always(self.options.data.as_deref()), |live| live.always)
    }

    pub(super) fn apply_always(&mut self, always: bool) {
        let Some(live) = self.live.as_mut() else { return };
        live.always = always;
        if let Some(bar) = &live.bar {
            bar.ask(bar::Ask::Set((always && self.options.host.is_none()).then(|| bar::strip(self.monitor, self.view.scale))));
        }
        let cover = self.cover();
        self.event(Event::Cover(cover));
    }

    fn pin(&self, key: &str) -> Option<group::Pin> {
        let live = self.live.as_ref()?;
        let app = self.view.apps.iter().find(|a| a.key == key)?;
        let all = group::groups(&live.pins, &live.list);
        let group = all.iter().find(|g| g.key == key)?;
        if let Some(pin) = group.pin {
            return live.pins.get(pin).cloned();
        }
        let first = group.windows.first()?;
        let open = if first.app_id.is_empty() { first.exe.clone() } else { format!("{}{}", pins::APPS, first.app_id) };
        if open.is_empty() { return None; }
        Some(group::Pin { name: app.name.clone(), app_id: first.app_id.clone(), exe: first.exe.clone(), open })
    }

    fn toggle_pin(&mut self, key: &str) -> bool {
        let Some(data) = &self.options.data else { return false };
        let Some(pin) = self.pin(key) else { return false };
        let Some(live) = &mut self.live else { return false };
        let mut next = live.pins.clone();
        if let Some(i) = next.iter().position(|p| p == &pin) {
            next.remove(i);
        } else {
            next.push(pin);
        }
        if write_state(data, "dock-pins.json", pins::to_text(&next).as_bytes()).is_err() {
            return false;
        }
        live.pins = next;
        self.rebuild();
        self.draw();
        true
    }

    fn window_for(&self, key: &str, id: isize) -> Option<HWND> {
        use crate::list::Desk;
        let live = self.live.as_ref()?;
        let known = live.list.windows().iter().find(|window| window.id == id)?;
        let current = Real.seen(id)?;
        if (known.exe.is_empty() && known.app_id.is_empty()) || (known.exe.as_str(), known.app_id.as_str()) != (current.exe.as_str(), current.app_id.as_str()) {
            return None;
        }
        let app = self.view.apps.iter().find(|a| a.key == key)?;
        app.windows.iter().any(|window| window.id == id).then_some(HWND(id as *mut _))
    }
}

fn title(app: &crate::model::App) -> String {
    if app.windows.len() > 1 { format!("{} · {} windows", app.name, app.windows.len()) } else { app.name.clone() }
}

fn window_rows(app: &crate::model::App, preview: bool) -> Vec<Row> {
    app.windows.iter().map(|w| {
        let title = if w.title.is_empty() { &app.name } else { &w.title };
        let mut row = Row::new(&format!("window:{}", w.id), title, Some(Action::Focus(app.key.clone(), w.id, false)));
        row.face = Some(app.face.clone());
        row.close = Some(Action::Close(app.key.clone(), w.id));
        row.preview = preview.then_some(w.id);
        row
    }).collect()
}

fn write_setting(folder: &Path, key: &str, value: bool) -> std::io::Result<()> {
    let mut settings = match std::fs::read(folder.join("dock.json")) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => return Err(e),
    };
    settings.insert(key.into(), value.into());
    write_state(folder, "dock.json", &serde_json::to_vec_pretty(&settings)?)
}

fn write_state(folder: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let temp = folder.join(format!("{name}.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| std::fs::rename(&temp, folder.join(name)));
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

/// Start an app away from the dock's own thread. Windows keeps the caller until the app has started or he has answered
/// its prompt, and hands the caller other messages meanwhile, which the dock would have been too busy to hear.
fn launch(target: String, heart: HWND) -> bool {
    let heart = heart.0 as isize;
    std::thread::Builder::new().name("start-app".into()).spawn(move || {
        if !shell(&target) {
            // Safety: plain numbers go to our own window. One that has gone only makes it fail.
            unsafe { let _ = PostMessageW(Some(HWND(heart as *mut _)), WM_NOT_STARTED, WPARAM(0), LPARAM(0)); }
        }
    }).is_ok()
}

fn shell(target: &str) -> bool {
    let target = wide(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // This thread ends straight after, so Windows has to finish before it returns.
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(target.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // Safety: Windows opens one concrete shell identity. It isn't a command line or a shell program. COM is this
    // thread's own, and is let go only if it was taken.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let done = ShellExecuteExW(&mut info);
        if com { CoUninitialize(); }
        // Saying No to Windows' prompt isn't a failure.
        done.is_ok() || done.is_err_and(|e| e.code() == ERROR_CANCELLED.to_hresult())
    }
}

fn focus(window: HWND, toggle: bool) -> bool {
    // Safety: the caller checked this is the current window of the selected app.
    unsafe {
        if toggle && GetForegroundWindow() == window {
            return ShowWindowAsync(window, SW_MINIMIZE).as_bool();
        }
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        SetForegroundWindow(window).as_bool()
    }
}

fn close(window: HWND) -> bool {
    // Safety: asks the selected app to close a window, allowing it to prompt for its unsaved changes.
    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() }
}

fn windows_panel(key: u8) -> bool {
    let input = |key, up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let key = VIRTUAL_KEY(key.into());
    let gesture = [input(VK_LWIN, false), input(key, false), input(key, true), input(VK_LWIN, true)];
    // Safety: this only runs after the matching dock cell was invoked on a real dock.
    let sent = unsafe { SendInput(&gesture, size_of::<INPUT>() as i32) } as usize;
    if sent > 0 && sent < gesture.len() {
        // Windows accepted only part of the sequence. Release both keys so neither stays down.
        unsafe { SendInput(&gesture[2..], size_of::<INPUT>() as i32); }
    }
    sent == gesture.len()
}
