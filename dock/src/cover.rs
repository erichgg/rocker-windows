//! What has the dock's screen: nothing, a window that wants the dock's room, or a full-screen app.
//!
//! Telling a game from a maximized window is the part rivals get wrong when they guess from sizes alone. These are
//! PixelPerch's rules and its test cases (`cover_of` in `src/taskbar/hide.rs`, and `is_fullscreen` and `is_desktop` in
//! `src/monitors.rs`, at commit 0137615, MIT, Copyright (c) 2026 Rover1218). The notice is in dock/COPIED.md.
//!
//! - A maximized window only wants room, even when it's exactly the screen's size.
//! - A window with no frame at all that is exactly the screen is a game.
//! - Anything that covers the screen while Windows says a full-screen app has it is one, frame or not.
//! - A game on another screen doesn't hide this screen's dock.

use crate::model::Rect;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Cover {
    /// Nothing that minds the dock.
    #[default]
    Clear,
    /// A window wants the dock's room.
    Window,
    /// A full-screen app or game. Everything stops and nothing is drawn.
    Full,
}

/// A window on the dock's screen that isn't minimized.
#[derive(Clone, Debug, PartialEq)]
pub struct On {
    pub at: Rect,
    pub maximized: bool,
    /// Snapped to a side or a corner.
    pub snapped: bool,
    /// It has a border that can be dragged, or a title bar, even one it draws itself.
    pub framed: bool,
    pub class: String,
}

/// Windows' own, which cover the screen and are never a full-screen app.
const NEVER_FULL: [&str; 5] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Windows.UI.Core.CoreWindow"];

/// The desktop's own window. It's behind everything, until "Show desktop" lifts it in front of the windows that can't
/// be minimized.
pub fn is_desktop(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

/// True when a window covers the whole screen and isn't Windows' own.
pub fn covers(window: Rect, screen: Rect, class: &str) -> bool {
    !NEVER_FULL.contains(&class) && window.x <= screen.x && window.y <= screen.y && window.right() >= screen.right() && window.bottom() >= screen.bottom()
}

/// Only windows still visible above the desktop count, including those behind
/// a small foreground window. Arranged top halves alone leave the dock floating.
pub fn solid(windows: &[On], strip: Rect) -> bool {
    windows.iter().take_while(|w| !is_desktop(&w.class)).any(|w| {
        w.at.x < strip.right() && w.at.right() > strip.x
            && (w.maximized || (w.snapped && w.at.bottom() >= strip.y - 1))
    })
}

/// What Windows itself says about the screen, asked when a window changes and never on a timer.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Says {
    /// "A Direct3D game holds the screen", or "busy", which Microsoft says some games give instead.
    pub state: bool,
    /// The last word to our registered bar: a full-screen app opened (true) or closed (false) somewhere.
    pub bar: bool,
}

impl Says {
    // Neither shell signal identifies the monitor that owns the foreground app.
    pub fn game_here(self, foreground_here: bool) -> bool {
        foreground_here && self.game()
    }

    pub fn game(self) -> bool {
        self.state || self.bar
    }

    /// What's left of Windows' word when Rocker's own window fills another screen. That window is what Windows means then, so it says
    /// nothing about an ordinary maximized window on the main screen. A game without a frame still shows by its size.
    ///
    /// `kept` is when the bottom of the main screen is kept for a bar. An ordinary maximized window stops above that, so one with a
    /// frame that covers the whole screen anyway is a game.
    pub fn about(self, front: Option<&On>, kept: bool, elsewhere: impl FnOnce() -> bool) -> Says {
        if self.game() && front.is_none_or(|w| w.framed && w.maximized && !kept) && elsewhere() { Says::default() } else { self }
    }
}

/// `windows` are the ones on this screen with the front one first, and the desktop's own window among them. `pieces`
/// are where the dock's two pieces are drawn. `always` is his "Always show the dock" setting.
pub fn cover(windows: &[On], screen: Rect, pieces: &[Rect], always: bool, game: bool) -> Cover {
    let fills = |w: &On| covers(w.at, screen, &w.class) && (!w.maximized || (!w.framed && w.at == screen) || game);
    // What's behind the desktop can't be seen.
    let windows = windows.split(|w| is_desktop(&w.class)).next().unwrap_or_default();
    // Only the one in front. With another window in front of a full-screen one, he's using that one.
    if windows.first().is_some_and(fills) {
        return Cover::Full;
    }
    // With "Always show the dock" on, the dock keeps its strip, and a maximized window stops above it.
    if always {
        return Cover::Clear;
    }
    let under = |w: &On| pieces.iter().any(|p| w.at.touches(*p));
    let wants_room = |w: &On| w.maximized || fills(w) || (w.snapped && under(w));
    if windows.iter().any(wants_room) { Cover::Window } else { Cover::Clear }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_maximized_or_bottom_snapped_window_decides() {
        let strip = crate::bar::strip(SCREEN, 1.);
        let small = win(Rect::new(200, 200, 500, 500), false, false);
        let max = win(Rect::new(-8, -8, 1936, 1048), true, false);
        let mut list = vec![small.clone(), max.clone(), max.clone()];
        assert!(solid(&list, strip));
        list.pop();
        assert!(solid(&list, strip));
        list.pop();
        assert!(!solid(&list, strip));
        for x in [0, 960] {
            assert!(solid(&[win(Rect::new(x, 0, 960, 1032), false, true)], strip));
            assert!(!solid(&[win(Rect::new(x, 0, 960, 516), false, true)], strip));
        }
        assert!(!solid(&[win(Rect::new(1920, 0, 1920, 1080), true, false)], strip));
        assert!(!solid(&[On { class: "WorkerW".into(), ..small }, max], strip));
    }

    const SCREEN: Rect = Rect::new(0, 0, 1920, 1080);
    /// The two pieces at the bottom of that screen: apps in the middle, status at the right.
    const PIECES: [Rect; 2] = [Rect::new(700, 998, 520, 68), Rect::new(1519, 998, 387, 68)];

    fn win(at: Rect, maximized: bool, snapped: bool) -> On {
        On { at, maximized, snapped, framed: true, class: "App".into() }
    }

    fn sees(windows: &[On], always: bool) -> Cover {
        cover(windows, SCREEN, &PIECES, always, false)
    }

    // PixelPerch's cases, with their dock at the side swapped for ours at the bottom. Their "Maximized" mode is ours
    // with "Always show the dock" off, and their "Off" is ours with it on.

    #[test]
    fn rocker_filling_another_screen_isnt_a_game_on_this_one() {
        let window = win(SCREEN, true, false);
        for says in [Says { state: true, bar: false }, Says { state: false, bar: true }] {
            let now = says.about(Some(&window), false, || true);
            assert_eq!(cover(std::slice::from_ref(&window), SCREEN, &PIECES, true, now.game()), Cover::Clear);
            assert_eq!(says.about(None, false, || true), Says::default());
            // Between two windows there's nothing to say it's a game.
            assert_eq!(says.about(None, true, || true), Says::default());
            // Without Rocker there, Windows' word still counts.
            assert_eq!(says.about(Some(&window), false, || false), says);
            // A game without a frame counts either way.
            let game = On { framed: false, ..win(SCREEN, false, false) };
            assert_eq!(says.about(Some(&game), false, || true), says);
            assert_eq!(cover(&[game], SCREEN, &PIECES, true, false), Cover::Full);
        }
    }

    #[test]
    fn a_framed_game_over_the_kept_strip_is_a_game_with_rocker_on_another_screen() {
        let says = Says { state: true, bar: false };
        let game = win(SCREEN, true, false);
        let now = says.about(Some(&game), true, || true);
        assert_eq!(cover(&[game], SCREEN, &PIECES, true, now.game()), Cover::Full);
        // An ordinary maximized window stops above the strip, whatever Windows says.
        let editor = win(Rect::new(-8, -8, 1936, 1048), true, false);
        let now = says.about(Some(&editor), true, || true);
        assert_eq!(cover(&[editor], SCREEN, &PIECES, true, now.game()), Cover::Clear);
    }

    #[test]
    fn a_game_windows_says_holds_the_screen_removes_the_dock_even_with_a_frame() {
        // Older games: maximized, with a frame, exactly the screen (their issue 37).
        let game = win(SCREEN, true, false);
        assert_eq!(cover(&[game.clone()], SCREEN, &PIECES, false, false), Cover::Window);
        assert_eq!(cover(&[game.clone()], SCREEN, &PIECES, false, true), Cover::Full);
        assert_eq!(cover(&[game], SCREEN, &PIECES, true, true), Cover::Full);
        // A game on another screen doesn't send this one's dock away.
        let small = win(Rect::new(100, 100, 700, 500), false, false);
        assert_eq!(cover(&[small], SCREEN, &PIECES, true, true), Cover::Clear);
    }

    #[test]
    fn a_maximized_window_covers_the_dock_even_behind_a_small_one() {
        // Maximized windows hang a few pixels over the screen.
        let max = win(Rect::new(-8, -8, 1936, 1096), true, false);
        let small = win(Rect::new(400, 200, 500, 400), false, false);
        assert_eq!(sees(&[small.clone()], false), Cover::Clear);
        assert_eq!(sees(&[small, max.clone()], false), Cover::Window);
        assert_eq!(sees(&[max], true), Cover::Clear);
    }

    #[test]
    fn a_borderless_game_maximized_to_exactly_the_screen_removes_the_dock_either_way() {
        // No frame at all: it is the whole screen, as a game is.
        let game = On { framed: false, ..win(SCREEN, true, false) };
        for always in [false, true] {
            assert_eq!(sees(&[game.clone()], always), Cover::Full, "always {always}");
        }
    }

    #[test]
    fn an_app_drawing_its_own_title_bar_maximized_under_a_hidden_dock_only_wants_room() {
        // Some editors keep a frame that can be dragged but hang nothing over the edges, so they're exactly the
        // screen. Counting that as full screen sent PixelPerch's dock away and back, over and over.
        let editor = win(SCREEN, true, false);
        assert_eq!(sees(&[editor.clone()], false), Cover::Window);
        assert_eq!(sees(&[editor], true), Cover::Clear);
    }

    #[test]
    fn a_window_snapped_under_a_piece_covers_it_and_one_beside_them_does_not() {
        let left = win(Rect::new(0, 0, 960, 1080), false, true);
        let right = win(Rect::new(960, 0, 960, 1080), false, true);
        let top_left = win(Rect::new(0, 0, 960, 540), false, true);
        let far_left = win(Rect::new(0, 0, 640, 1080), false, true);
        assert_eq!(sees(&[left], false), Cover::Window, "under the apps piece");
        assert_eq!(sees(&[right], false), Cover::Window, "under both");
        assert_eq!(sees(&[top_left], false), Cover::Clear, "a corner that doesn't reach the bottom");
        assert_eq!(sees(&[far_left], false), Cover::Clear, "a third at the far side, beside the pieces");
        // One he only dragged down there isn't snapped, and goes behind the dock.
        assert_eq!(sees(&[win(Rect::new(600, 500, 800, 580), false, false)], false), Cover::Clear);
    }

    #[test]
    fn a_full_screen_app_in_front_removes_the_dock_either_way() {
        let full = win(SCREEN, false, false);
        let small = win(Rect::new(400, 200, 500, 400), false, false);
        for always in [false, true] {
            assert_eq!(sees(&[full.clone(), small.clone()], always), Cover::Full);
        }
        // With another window in front of it, he's using that one.
        assert_eq!(sees(&[small.clone(), full.clone()], true), Cover::Clear);
        assert_eq!(sees(&[small, full], false), Cover::Window);
    }

    #[test]
    fn an_empty_screen_is_clear() {
        assert_eq!(sees(&[], false), Cover::Clear);
        assert_eq!(sees(&[], true), Cover::Clear);
    }

    #[test]
    fn nothing_behind_the_lifted_desktop_hides_the_dock() {
        let desktop = On { class: "WorkerW".into(), ..win(SCREEN, false, false) };
        let game = win(SCREEN, false, false);
        assert_eq!(sees(&[desktop.clone(), game.clone()], false), Cover::Clear);
        assert_eq!(sees(&[game, desktop], false), Cover::Full);
    }

    #[test]
    fn full_screen_needs_the_whole_screen_and_is_never_windows_own() {
        assert!(covers(SCREEN, SCREEN, "MadeUpBrowser"));
        assert!(!covers(SCREEN, SCREEN, "WorkerW"));
        assert!(!covers(SCREEN, SCREEN, "Progman"));
        assert!(!covers(Rect::new(0, 0, 1920, 1040), SCREEN, "MadeUpBrowser"));
        assert!(covers(Rect::new(-8, -8, 1936, 1096), SCREEN, "MadeUpGame"));
    }

    #[test]
    fn a_game_elsewhere_does_not_promote_a_maximized_editor() {
        let editor = win(SCREEN, true, false);
        let says = Says { state: true, bar: true };
        let view = |here| cover(std::slice::from_ref(&editor), SCREEN, &PIECES, false, says.game_here(here));
        assert_eq!(view(false), Cover::Window);
        assert_eq!(view(true), Cover::Full);
    }

    #[test]
    fn windows_word_counts_from_either_signal() {
        assert!(!Says::default().game());
        assert!(Says { state: true, bar: false }.game());
        assert!(Says { state: false, bar: true }.game());
    }
}
