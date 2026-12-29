//! Wi-Fi and Bluetooth on and off. Windows' own buttons for them were on the taskbar that Rocker's replaces.
//!
//! This switches the radio, the same as Windows' button does. It joins no network and reads no names: the list of
//! networks is Windows' own page.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use slint::ComponentHandle;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};

use crate::tools::steady;
use crate::{Desk, DeskWindow};

/// None for one this PC doesn't have.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Radios {
    wifi: Option<bool>,
    bluetooth: Option<bool>,
    /// Wi-Fi is on a network now.
    joined: bool,
}

fn kind(wifi: bool) -> RadioKind {
    if wifi { RadioKind::WiFi } else { RadioKind::Bluetooth }
}

/// Asks Windows, so never on the thread that draws.
fn read() -> windows::core::Result<Radios> {
    if let Some(folder) = desk_control::fake::folder() {
        // A test says what it has in radios.txt, such as "wifi off, bluetooth on".
        let says = std::fs::read_to_string(folder.join("radios.txt")).unwrap_or_else(|_| "wifi on, bluetooth on".into());
        let one = |name: &str| says.contains(name).then(|| says.contains(&format!("{name} on")));
        return Ok(Radios { wifi: one("wifi"), bluetooth: one("bluetooth"), joined: one("wifi") == Some(true) });
    }
    let mut now = Radios { joined: crate::tray::wifi_joined(), ..Default::default() };
    for radio in Radio::GetRadiosAsync()?.join()? {
        let on = radio.State()? == RadioState::On;
        // With two of a kind, one that's on counts.
        let seen = match radio.Kind()? {
            RadioKind::WiFi => &mut now.wifi,
            RadioKind::Bluetooth => &mut now.bluetooth,
            _ => continue,
        };
        *seen = Some(on || *seen == Some(true));
    }
    Ok(now)
}

/// Switches every radio of the kind, and says whether Windows let it.
fn switch(wifi: bool, on: bool) -> windows::core::Result<bool> {
    if let Some(folder) = desk_control::fake::folder() {
        let now = read()?;
        let (wifi, bluetooth) = if wifi { (Some(on), now.bluetooth) } else { (now.wifi, Some(on)) };
        let one = |name: &str, on: Option<bool>| on.map(|on| format!("{name} {}", if on { "on" } else { "off" }));
        let says: Vec<_> = [one("wifi", wifi), one("bluetooth", bluetooth)].into_iter().flatten().collect();
        return Ok(std::fs::write(folder.join("radios.txt"), says.join(", ")).is_ok());
    }
    if Radio::RequestAccessAsync()?.join()? != RadioAccessStatus::Allowed {
        return Ok(false);
    }
    let mut done = false;
    for radio in Radio::GetRadiosAsync()?.join()? {
        if radio.Kind()? == kind(wifi) {
            done = radio.SetStateAsync(if on { RadioState::On } else { RadioState::Off })?.join()? == RadioAccessStatus::Allowed;
            if !done {
                break;
            }
        }
    }
    Ok(done)
}

fn show(desk: &Desk, now: Radios) {
    desk.set_has_wifi(now.wifi.is_some());
    desk.set_wifi(now.wifi == Some(true));
    desk.set_wifi_joined(now.joined);
    desk.set_has_bluetooth(now.bluetooth.is_some());
    desk.set_bluetooth(now.bluetooth == Some(true));
}

fn failed(desk: &Desk, wifi: bool) {
    let words = "Windows didn’t switch it".into();
    if wifi { desk.set_wifi_error(words) } else { desk.set_bluetooth_error(words) }
}

/// The first look, begun before the panel is made.
pub struct First(mpsc::Receiver<Radios>);

impl First {
    /// The panel's height depends on it, so the panel waits a moment for it. The next look brings whatever came too late.
    pub fn put(self, ui: &DeskWindow) {
        if let Ok(now) = self.0.recv_timeout(Duration::from_millis(150)) {
            show(&ui.global::<Desk>(), now);
        }
    }
}

pub fn connect(ui: &DeskWindow) -> First {
    let (found, first) = mpsc::channel();
    let _ = thread::Builder::new().name("radios".into()).spawn(move || read().map(|now| found.send(now)));
    let desk = ui.global::<Desk>();
    // One question to Windows at a time, and what a switch found beats a look that began before it.
    let busy = Rc::new(Cell::new(false));
    let turn = Rc::new(Cell::new(0u32));
    // The thread that draws is the only one that touches these two.
    thread_local! {
        static NOW: std::cell::RefCell<Option<(Rc<Cell<bool>>, Rc<Cell<u32>>)>> = const { std::cell::RefCell::new(None) };
    }
    NOW.with(|now| *now.borrow_mut() = Some((busy.clone(), turn.clone())));
    let after = |window: slint::Weak<DeskWindow>, began: u32, found: Option<Radios>, wrong: Option<bool>| {
        let _ = steady::show(&window, move |ui| {
            NOW.with(|now| {
                let now = now.borrow();
                let Some((busy, turn)) = now.as_ref() else { return };
                if turn.get() != began { return; }
                busy.set(false);
                let desk = ui.global::<Desk>();
                if let Some(found) = found { show(&desk, found); }
                if let Some(wifi) = wrong { failed(&desk, wifi); }
            });
        });
    };

    let (weak, reading, at) = (ui.as_weak(), busy.clone(), turn.clone());
    desk.on_check_radios(move || {
        let Some(ui) = weak.upgrade() else { return };
        if reading.get() || ui.window().is_minimized() { return; }
        reading.set(true);
        let (window, began) = (ui.as_weak(), at.get());
        if thread::Builder::new().name("radios".into()).spawn(move || after(window, began, read().ok(), None)).is_err() {
            reading.set(false);
        }
    });

    let weak = ui.as_weak();
    desk.on_switch_radio(move |wifi, on| {
        let Some(ui) = weak.upgrade() else { return };
        let desk = ui.global::<Desk>();
        desk.set_wifi_error("".into());
        desk.set_bluetooth_error("".into());
        // It moves under the finger, and goes back if Windows refuses.
        if wifi { desk.set_wifi(on); desk.set_wifi_joined(false); } else { desk.set_bluetooth(on); }
        turn.set(turn.get().wrapping_add(1));
        busy.set(true);
        let (window, began) = (ui.as_weak(), turn.get());
        let started = thread::Builder::new().name("radios".into()).spawn(move || {
            let done = switch(wifi, on).unwrap_or(false);
            after(window, began, read().ok(), (!done).then_some(wifi));
        });
        if started.is_err() {
            busy.set(false);
            failed(&desk, wifi);
        }
    });

    desk.on_radio_page(|wifi| crate::files::open_settings(if wifi { "ms-settings:network-wifi" } else { "ms-settings:bluetooth" }));
    First(first)
}
