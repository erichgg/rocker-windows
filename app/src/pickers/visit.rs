use super::*;

impl Visit {
    fn new(ui: &DeskWindow, tab: i32) -> Option<Self> {
        // No limit: dragging the window's corner asks faster than one answer comes back, and a full line isn't a dead tray.
        let (tx, rx) = mpsc::channel();
        let visit = Self {
            tx,
            closed: Arc::new(AtomicBool::new(false)),
            latest: Arc::default(),
            shown: Arc::default(),
            size: [900., 560., 14., ui.window().scale_factor()],
            tab,
            owner: Arc::default(),
        };
        let (closed, latest, shown) = (visit.closed.clone(), visit.latest.clone(), visit.shown.clone());
        let owner = visit.owner.clone();
        let weak = ui.as_weak();
        std::thread::Builder::new()
            .name("page in window".into())
            .spawn(move || {
                if let Err(e) = relay(weak.clone(), rx, closed.clone(), latest, shown, owner) {
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        if !closed.swap(true, Ordering::AcqRel) {
                            fail(&ui, tab, e.kind() == io::ErrorKind::Unsupported);
                        }
                    });
                }
            })
            .ok()?;
        Some(visit)
    }

    fn send(&mut self, ui: &DeskWindow, action: &str, arg: &str, n: usize) {
        if matches!(action, "refresh" | "edit" | "up" | "down" | "escape") {
            let owner = crate::tray::running().map(crate::tray::owner).unwrap_or(0);
            let old = self.owner.load(Ordering::Acquire);
            if (old != 0 && old != owner) || (self.closed.load(Ordering::Acquire) && owner != 0) {
                // Only the query carries over. An action or a row number from
                // the old process must never be sent to the new one.
                let tab = self.tab;
                let Some(mut next) = Self::new(ui, tab) else { return fail(ui, tab, false) };
                next.size = self.size;
                *self = next;
                let typed = if tab == FIND {
                    frame::clear_search(ui);
                    ui.global::<Finder>().get_typed()
                } else {
                    frame::clear_clips(ui);
                    ui.global::<History>().get_typed()
                };
                self.send(ui, "edit", &typed, 0);
                if matches!(action, "edit" | "refresh") { return; }
            }
        }
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let serial = self.latest.fetch_add(1, Ordering::AcqRel) + 1;
        let ask =
            Ask { tab: self.tab, size: self.size, action: action.into(), arg: arg.into(), n, steps: 1, shown: self.shown.load(Ordering::Acquire), serial };
        // The tray opens apps and switches to windows, and Windows lets it come to the front only when we say so.
        if !matches!(ask.action.as_str(), "size" | "refresh" | "details") {
            let owner = self.owner.load(Ordering::Acquire);
            if owner != 0 {
                // SAFETY: a plain number goes in. Refused when we aren't at the front, and then nothing changes.
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(owner) };
            }
        }
        if self.tx.send(ask).is_err() {
            self.closed.store(true, Ordering::Release);
            fail(ui, self.tab, false);
        }
    }
}

fn bind(ui: &DeskWindow, active: &Active) {
    let finder = ui.global::<Finder>();
    let history = ui.global::<History>();
    macro_rules! on {
        ($global:ident, $tab:expr, $name:ident, |$w:ident, $v:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, active) = (ui.as_weak(), active.clone());
            $global.$name(move |$($arg),*| {
                let Some($w) = weak.upgrade() else { return };
                let Ok(mut slot) = active.try_borrow_mut() else { return };
                if let Some($v) = slot.as_mut().filter(|v| v.tab == $tab) { $body }
            });
        }};
    }
    macro_rules! common {
        ($global:ident, $tab:expr, $ty:ty) => {
            on!($global, $tab, on_sized, |ui, v, w, h, rem| {
                let size = [w, h, rem, ui.window().scale_factor()];
                if w > 0. && h > 0. && v.size != size {
                    v.size = size;
                    v.send(&ui, "size", "", 0);
                }
            });
            on!($global, $tab, on_refresh, |ui, v| v.send(&ui, "refresh", "", 0));
            on!($global, $tab, on_edited, |ui, v| v.send(&ui, "edit", &ui.global::<$ty>().get_typed(), 0));
            on!($global, $tab, on_move, |ui, v, by, pages| v.send(&ui, if by < 0 { "up" } else { "down" }, "", pages as usize));
            on!($global, $tab, on_pick, |ui, v, n| v.send(&ui, "pick", "", n as usize));
            on!($global, $tab, on_do, |ui, v, what| v.send(&ui, "do", &what, 0));
            on!($global, $tab, on_escape, |ui, v| v.send(&ui, "escape", "", 0));
        };
    }
    common!(finder, FIND, Finder);
    common!(history, HISTORY, History);
    on!(finder, FIND, on_details, |ui, v| v.send(&ui, "details", "", 0));
    on!(finder, FIND, on_key, |ui, v, key| v.send(&ui, "key", &key, 0));
    on!(finder, FIND, on_apps, |ui, v| v.send(&ui, "apps", "", 0));
    on!(finder, FIND, on_power, |ui, v| v.send(&ui, "power", "", 0));
    on!(finder, FIND, on_power_action, |ui, v, n| v.send(&ui, "power-action", "", n as usize));
    on!(finder, FIND, on_app_action, |ui, v, action| v.send(&ui, "app-action", &action, 0));
    on!(finder, FIND, on_recent_action, |ui, v, n| v.send(&ui, "recent-action", "", n as usize));
    on!(history, HISTORY, on_turn, |ui, v, on| v.send(&ui, "turn", "", on as usize));
    on!(history, HISTORY, on_keep_for, |ui, v, days| v.send(&ui, "keep-for", "", days as usize));
    on!(history, HISTORY, on_clear, |ui, v, all| v.send(&ui, "clear", "", all as usize));
    on!(history, HISTORY, on_keep_firefox, |ui, v| v.send(&ui, "keep-firefox", "", 0));
}

pub fn connect(ui: &DeskWindow) -> impl Fn(&DeskWindow, i32) + use<> {
    let active = Active::default();
    bind(ui, &active);
    let switch = move |ui: &DeskWindow, tab| {
        let tab = if tab == FIND && !ui.global::<crate::Desk>().get_search_ready() { -1 } else { tab };
        let mut slot = active.borrow_mut();
        if let Some(v) = slot.as_ref()
            && v.tab == tab
            && !v.closed.load(Ordering::Acquire)
        {
            if tab == FIND {
                let f = ui.global::<Finder>();
                f.set_focus_request(f.get_focus_request().wrapping_add(1));
            } else {
                let h = ui.global::<History>();
                h.set_focus_request(h.get_focus_request().wrapping_add(1));
            }
            return;
        }
        let mut again = None;
        if let Some(old) = slot.take() {
            let last = old.tab;
            // The page stays where it is when it's asked for again, so nothing would measure it.
            again = (tab == last).then_some(old.size);
            drop(old);
            if last == FIND {
                frame::clear_search(ui);
                if tab != last { ui.global::<Finder>().set_typed(Default::default()); }
            } else {
                frame::clear_clips(ui);
                if tab != last { ui.global::<History>().set_typed(Default::default()); }
            }
        }
        if !matches!(tab, FIND | HISTORY) {
            return;
        }
        // No tray is launched by the in-memory drawing test.
        if !cfg!(feature = "try") && crate::tray::running().is_none() {
            crate::ask_tray(ui, "shown");
        }
        let Some(mut visit) = Visit::new(ui, tab) else { return fail(ui, tab, false) };
        let typed = if tab == FIND { ui.global::<Finder>().get_typed() } else { ui.global::<History>().get_typed() };
        if let Some(size) = again {
            visit.size = size;
            if tab == FIND {
                let f = ui.global::<Finder>();
                f.set_focus_request(f.get_focus_request().wrapping_add(1));
            } else {
                let h = ui.global::<History>();
                h.set_focus_request(h.get_focus_request().wrapping_add(1));
            }
        }
        if typed.is_empty() { visit.send(ui, "open", "", 0); } else { visit.send(ui, "edit", &typed, 0); }
        *slot = Some(visit);
    };
    let (weak, update) = (ui.as_weak(), switch.clone());
    ui.global::<Finder>().on_availability_changed(move || {
        if let Some(ui) = weak.upgrade() { update(&ui, FIND); }
    });
    switch
}
