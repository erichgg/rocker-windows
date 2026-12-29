//! Separate queues keep a slow shell, network, or file read out of the
//! tray loop and out of one another's way. Only the tray applies replies.
use super::*;
use std::sync::{Mutex, mpsc::SyncSender};

struct Request<T> {
    id: u64,
    value: T,
    hold: bool,
}

pub(super) const ICON_DONE: u32 = WM_APP + 114;
pub(super) const SETTINGS_DONE: u32 = WM_APP + 115;
pub(super) const NETWORK_DONE: u32 = WM_APP + 116;

pub(super) struct Work<T, U> {
    pending: Arc<Mutex<Option<Request<T>>>>,
    wake: SyncSender<()>,
    combine: fn(T, T) -> T,
    answers: Receiver<(u64, U)>,
    serial: Cell<u64>,
    name: &'static str,
}

impl<T: Send + 'static, U: Send + 'static> Work<T, U> {
    pub fn new(window: HWND, engine: Arc<Engine>, done: u32, name: &'static str,
               run: fn(T, HWND, &Engine) -> U, combine: fn(T, T) -> T) -> Self {
        let tray = window as isize;
        let (wake, inbox) = std::sync::mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(None::<Request<T>>));
        let next = pending.clone();
        let (results, answers) = channel();
        let log = engine.clone();
        if let Err(error) = thread::Builder::new().name(name.into()).spawn(move || {
            let mut reported = None::<Instant>;
            while inbox.recv().is_ok() {
                // Never hold the slot across I/O. A thousand notifications
                // during a stalled call still leave just one update waiting.
                let Some(Request { id, value, hold }) = next.lock().unwrap_or_else(|e| e.into_inner()).take() else { continue };
                let started = Instant::now();
                let cpu = thread_cpu();
                if hold { sleep(Duration::from_millis(1150)); }
                let result = run(value, tray as HWND, &engine);
                let elapsed = started.elapsed();
                if elapsed > Duration::from_secs(1) && reported.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
                    reported = Some(Instant::now());
                    let cpu = cpu.zip(thread_cpu()).map_or_else(|| "unavailable".into(),
                        |(a, b)| format!("{} ms", b.saturating_sub(a) / 10_000));
                    engine.log().line(&format!("Slow tray worker: {name} took {} ms, thread CPU {cpu}", elapsed.as_millis()));
                }
                if results.send((id, result)).is_err() { break; }
                // SAFETY: notification only. No pointers cross threads.
                unsafe { PostMessageW(tray as HWND, done, 0, 0); }
            }
        }) {
            log.log().line(&format!("FAILED starting tray worker {name}: {error}"));
        }
        Self { pending, wake, combine, answers, serial: Cell::new(0), name }
    }

    pub fn ask(&self, request: T) {
        let id = self.serial.get().wrapping_add(1);
        self.serial.set(id);
        #[cfg(not(feature = "released"))]
        let hold = HOLD.get() == Some(self.name);
        #[cfg(not(feature = "released"))]
        if hold { HOLD.set(None); }
        #[cfg(feature = "released")]
        let hold = false;
        let mut slot = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let (value, hold) = match slot.take() {
            Some(old) => ((self.combine)(old.value, request), hold || old.hold),
            None => (request, hold),
        };
        *slot = Some(Request { id, value, hold });
        drop(slot);
        let _ = self.wake.try_send(());
    }

    pub fn latest(&self) -> Option<U> {
        self.answers.try_iter().find_map(|(id, value)| (id == self.serial.get()).then_some(value))
    }

    pub fn finish(&self, limit: Duration) {
        let end = Instant::now() + limit;
        while let Ok((id, _)) = self.answers.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if id == self.serial.get() { break; }
        }
    }
}

pub(super) struct IconUpdate {
    pub what: NOTIFY_ICON_MESSAGE,
    pub light: bool,
    pub dot: bool,
    pub says: String,
    pub look: rocker_theme::Look,
    pub size: u32,
}

impl IconUpdate {
    // Preserve Add and its version handshake when a newer picture arrives.
    pub fn combine(old: Self, mut new: Self) -> Self {
        if old.what == NIM_ADD && new.what == NIM_MODIFY { new.what = NIM_ADD; }
        new
    }

    pub fn send(self, window: HWND, engine: &Engine) -> (NOTIFY_ICON_MESSAGE, bool) {
        let took = self.apply(window, engine);
        if self.what == NIM_MODIFY && let Some(folder) = desk_control::fake::folder() {
            let icon = if self.dot { "dot" } else { "plain" };
            desk_control::fake::note(&folder, &format!("icon {}{icon} {}", if took { "" } else { "not taken: " }, self.says));
        }
        (self.what, took)
    }

    fn apply(&self, window: HWND, engine: &Engine) -> bool {
        let draw = if self.dot { rocker_theme::icon_with_dot } else { rocker_theme::icon };
        let picture = draw(ThemeIcon::Rocker, &self.look, !self.light, self.size).handle();
        let picture = picture.inspect_err(|e| engine.log().line(&format!("FAILED drawing the icon: {e}"))).map_or(null_mut(), |i| i.0);
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON,
            hIcon: picture,
            ..Default::default()
        };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // The last place stays empty, because that's how Windows knows where the words end.
        self.says.encode_utf16().take(data.szTip.len() - 1).enumerate().for_each(|(i, c)| data.szTip[i] = c);
        // SAFETY: `data` is sized as Windows asks. The taskbar keeps its own copy of the icon.
        unsafe {
            // Explorer can refuse a change while retaining the old icon.
            // A retry must also handle the opposite case after a restart.
            let took = Shell_NotifyIconW(self.what, &data) != 0
                || (self.what == NIM_ADD && Shell_NotifyIconW(NIM_MODIFY, &data) != 0);
            if took && self.what == NIM_ADD { Shell_NotifyIconW(NIM_SETVERSION, &data); }
            DestroyIcon(picture); // the taskbar keeps a copy
            took
        }
    }
}
