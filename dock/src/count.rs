//! Which windows get a cell on the dock. The rule is Alt+Tab's, which is also Windows' own taskbar's: a window he can
//! see, that isn't hidden on another desktop, and that is either marked as an app's window or stands alone, can take
//! the keyboard, and isn't a tool window.
//!
//! `Facts` and `counts` are PixelPerch's `WinFacts` and `counts_as_task` (`src/taskbar/tasks.rs` at commit 0137615,
//! MIT, Copyright (c) 2026 Rover1218), with our window classes in place of theirs. The notice is in dock/COPIED.md.

/// What the rule needs to know about one window.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Facts {
    pub visible: bool,
    /// Windows is hiding it: it's on another virtual desktop, or it's an app Windows keeps ready but asleep.
    pub cloaked: bool,
    /// It belongs to another window, as a dialog does.
    pub owned: bool,
    pub tool: bool,
    /// It asked for a taskbar button whatever else is true.
    pub app_window: bool,
    pub no_activate: bool,
    /// It asked to be left off taskbars (`ITaskList_Deleted`).
    pub deleted: bool,
    pub class: String,
}

/// Windows' own shell, which never gets a cell. Start, Search, and Windows' other panels are all `CoreWindow`s; a Store
/// app's own window is an `ApplicationFrameWindow`, which does count.
const SHELL: [&str; 5] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW", "Windows.UI.Core.CoreWindow"];

/// Every window class of ours starts with this, and none of them gets a cell.
pub const OURS: &str = "RockerDock";

pub fn counts(f: &Facts) -> bool {
    f.visible && !f.cloaked && !f.deleted && !SHELL.contains(&f.class.as_str()) && !f.class.starts_with(OURS) && (f.app_window || (!f.owned && !f.tool && !f.no_activate))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Facts {
        Facts { visible: true, class: "MadeUpApp".into(), ..Default::default() }
    }

    #[test]
    fn an_ordinary_window_counts() {
        assert!(counts(&plain()));
    }

    #[test]
    fn one_he_cant_see_doesnt() {
        assert!(!counts(&Facts { visible: false, ..plain() }));
        assert!(!counts(&Facts { cloaked: true, ..plain() }), "on another virtual desktop");
        assert!(!counts(&Facts { deleted: true, ..plain() }), "it asked to be left off");
    }

    #[test]
    fn a_dialog_or_a_tool_window_doesnt_unless_it_asks() {
        for odd in [Facts { owned: true, ..plain() }, Facts { tool: true, ..plain() }, Facts { no_activate: true, ..plain() }] {
            assert!(!counts(&odd), "{odd:?}");
            assert!(counts(&Facts { app_window: true, ..odd }));
        }
    }

    #[test]
    fn windows_own_shell_and_our_own_windows_never_do() {
        for class in ["Shell_TrayWnd", "Progman", "WorkerW", "Windows.UI.Core.CoreWindow", "RockerDock", "RockerDockCard"] {
            assert!(!counts(&Facts { class: class.into(), app_window: true, ..plain() }), "{class}");
        }
        assert!(counts(&Facts { class: "ApplicationFrameWindow".into(), ..plain() }), "a Store app's window");
    }
}
