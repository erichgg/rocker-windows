//! The list of open windows, kept right by what Windows tells us, and checked against the desk every few seconds in
//! case Windows' news never arrived.
//!
//! Windows says a window was made, closed, came to the front, changed its title, or is flashing (the shell's own
//! messages), and that one was hidden or shown without being closed (one hook, for "cloaked"). Each piece of news names
//! one window, and that window is read again from the desk. So news about a window that's already gone, or whose number
//! Windows has given to a new window, can't leave a wrong cell behind.
//!
//! The two sources are PixelPerch's (`src/taskbar/winwatch.rs` and `tasks.rs` at commit 0137615, MIT): the idea, and the
//! table of message numbers in `shell_news`. The notice is in dock/COPIED.md.

use super::count::{Facts, counts};

/// One window that has a cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: isize,
    pub title: String,
    /// The app's own ID, when the window or its program names one. Empty otherwise.
    pub app_id: String,
    /// Its program's whole path, in small letters. Empty when it can't be read, as for a program run as administrator.
    pub exe: String,
}

/// The desk as it is now. The real one asks Windows, and tests use a made-up one.
pub trait Desk {
    /// Every top-level window, the front one first.
    fn all(&self) -> Vec<isize>;
    /// `None` when the window is gone.
    fn facts(&self, id: isize) -> Option<Facts>;
    fn seen(&self, id: isize) -> Option<Seen>;
}

/// One thing Windows said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    Made(isize),
    Gone(isize),
    /// The window now in front. `None` when it's the desktop, or one that has no cell.
    Front(Option<isize>),
    /// Its title or icon changed, or it was hidden or shown without being closed.
    Changed(isize),
    /// It's flashing for him.
    Wants(isize),
    /// A window was minimized, maximized, or put back. The list doesn't change, but what covers the screen may have.
    Sized,
}

/// What a shell message means. `code` is its wParam and `window` its lParam.
pub fn shell_news(code: usize, window: isize) -> Option<News> {
    // HSHELL_WINDOWCREATED, WINDOWDESTROYED, WINDOWACTIVATED, GETMINRECT, REDRAW, and the high bit Windows adds for
    // "a full-screen window" (RUDEAPPACTIVATED) and "flashing" (FLASH).
    const MADE: usize = 1;
    const GONE: usize = 2;
    const FRONT: usize = 4;
    const SIZED: usize = 5;
    const REDRAW: usize = 6;
    const HIGH: usize = 0x8000;
    match code {
        MADE => Some(News::Made(window)),
        GONE => Some(News::Gone(window)),
        c if c == FRONT || c == FRONT | HIGH => Some(News::Front((window != 0).then_some(window))),
        SIZED => Some(News::Sized),
        REDRAW => Some(News::Changed(window)),
        c if c == REDRAW | HIGH => Some(News::Wants(window)),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    /// In the order they were first seen, so cells never change places by themselves.
    windows: Vec<Seen>,
    front: Option<isize>,
    wants: Vec<isize>,
}

fn counted(desk: &dyn Desk) -> Vec<isize> {
    desk.all().into_iter().filter(|id| desk.facts(*id).as_ref().is_some_and(counts)).collect()
}

impl List {
    /// Everything on the desk now. Asked once at the start, and again only after a full-screen app lets go.
    pub fn read(desk: &dyn Desk) -> List {
        let all = desk.all();
        let mut list = List::default();
        // The desk gives the front one first, and the oldest is most often at the back.
        for &id in all.iter().rev() {
            list.look(id, desk);
        }
        list.front = all.iter().copied().find(|id| list.has(*id));
        list
    }

    /// What the news left out: windows that count and have no cell, and cells whose window no longer counts.
    pub fn missed(&self, desk: &dyn Desk) -> Vec<News> {
        let counted = counted(desk);
        let made = counted.iter().rev().filter(|id| !self.has(**id)).map(|id| News::Made(*id));
        made.chain(self.windows.iter().filter(|w| !counted.contains(&w.id)).map(|w| News::Changed(w.id))).collect()
    }

    pub fn windows(&self) -> &[Seen] {
        &self.windows
    }

    pub fn front(&self) -> Option<isize> {
        self.front
    }

    pub fn wants(&self, id: isize) -> bool {
        self.wants.contains(&id)
    }

    pub fn has(&self, id: isize) -> bool {
        self.windows.iter().any(|w| w.id == id)
    }

    /// Quick checks the whole desktop at once. Keep the existing order, append new windows oldest
    /// first, and read each title and program at most once, even when the front window changed.
    pub fn poll(&mut self, desk: &dyn Desk, refresh: impl Fn(isize) -> bool, front: impl FnOnce(&List, &[isize]) -> Option<isize>) {
        let order = counted(desk);
        let mut new: std::collections::HashSet<_> = order.iter().copied().collect();
        self.windows.retain_mut(|w| {
            if !new.remove(&w.id) { return false; }
            if refresh(w.id) {
                let Some(now) = desk.seen(w.id) else { return false };
                *w = now;
            }
            true
        });
        for &id in order.iter().rev() {
            if new.contains(&id) && let Some(now) = desk.seen(id) {
                self.windows.push(now);
            }
        }
        self.wants.retain(|id| self.windows.iter().any(|w| w.id == *id));
        self.front = self.front.filter(|id| self.has(*id));
        let next = front(self, &order);
        if next != self.front {
            if let Some(id) = next && self.has(id) && !new.contains(&id) && !refresh(id) {
                self.update(id, desk.seen(id));
            }
            self.focus(next);
        }
    }

    fn look(&mut self, id: isize, desk: &dyn Desk) -> bool {
        self.update(id, desk.facts(id).filter(counts).and_then(|_| desk.seen(id)))
    }

    // Only the named window can change. Compare it in place instead of copying the whole list.
    fn update(&mut self, id: isize, now: Option<Seen>) -> bool {
        match (now, self.windows.iter().position(|w| w.id == id)) {
            (Some(seen), Some(at)) => {
                if self.windows[at] == seen { return false; }
                self.windows[at] = seen;
            }
            (Some(seen), None) => self.windows.push(seen),
            (None, Some(at)) => {
                self.windows.remove(at);
                self.wants.retain(|w| *w != id);
                if self.front == Some(id) {
                    self.front = None;
                }
            }
            (None, None) => return false,
        }
        true
    }

    fn focus(&mut self, id: Option<isize>) -> bool {
        let before = (self.front, self.wants.len());
        self.front = id.filter(|id| self.has(*id));
        // He's looking at it now, so it has stopped wanting him.
        self.wants.retain(|w| Some(*w) != self.front);
        before != (self.front, self.wants.len())
    }

    /// Take one piece of news. True when anything the dock shows may have changed.
    pub fn hear(&mut self, news: News, desk: &dyn Desk) -> bool {
        match news {
            News::Made(id) | News::Changed(id) => self.look(id, desk),
            News::Gone(id) => self.update(id, None),
            News::Front(id) => {
                // Some apps show a window first and ask for its cell later, and nobody is told. Coming to the front
                // is the moment to look.
                let changed = id.is_some_and(|id| self.look(id, desk));
                self.focus(id) || changed
            }
            News::Wants(id) => {
                let changed = self.look(id, desk);
                if self.has(id) && self.front != Some(id) && !self.wants.contains(&id) {
                    self.wants.push(id);
                    return true;
                }
                changed
            }
            News::Sized => false,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A desk of made-up windows.
    #[derive(Default)]
    pub struct Made {
        pub windows: RefCell<BTreeMap<isize, (Facts, Seen)>>,
        /// Front first.
        pub order: RefCell<Vec<isize>>,
    }

    impl Made {
        pub fn open(&self, id: isize, exe: &str, title: &str) {
            let facts = Facts { visible: true, class: "MadeUp".into(), ..Default::default() };
            self.windows.borrow_mut().insert(id, (facts, Seen { id, title: title.into(), app_id: String::new(), exe: exe.into() }));
            self.order.borrow_mut().insert(0, id);
        }

        pub fn close(&self, id: isize) {
            self.windows.borrow_mut().remove(&id);
            self.order.borrow_mut().retain(|w| *w != id);
        }

        pub fn change(&self, id: isize, with: impl FnOnce(&mut Facts, &mut Seen)) {
            if let Some((f, s)) = self.windows.borrow_mut().get_mut(&id) {
                with(f, s);
            }
        }
    }

    impl Desk for Made {
        fn all(&self) -> Vec<isize> {
            self.order.borrow().clone()
        }

        fn facts(&self, id: isize) -> Option<Facts> {
            self.windows.borrow().get(&id).map(|w| w.0.clone())
        }

        fn seen(&self, id: isize) -> Option<Seen> {
            self.windows.borrow().get(&id).map(|w| w.1.clone())
        }
    }

    fn ids(list: &List) -> Vec<isize> {
        list.windows().iter().map(|w| w.id).collect()
    }

    #[test]
    fn the_first_read_is_oldest_first_with_the_front_one_known() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        desk.open(2, "c:\\made\\paint.exe", "Paint");
        let list = List::read(&desk);
        assert_eq!(ids(&list), [1, 2]);
        assert_eq!(list.front(), Some(2));
    }

    #[test]
    fn a_new_window_joins_the_end_and_a_closed_one_leaves() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        let mut list = List::read(&desk);
        desk.open(2, "c:\\made\\paint.exe", "Paint");
        assert!(list.hear(News::Made(2), &desk));
        assert_eq!(ids(&list), [1, 2]);
        desk.close(1);
        assert!(list.hear(News::Gone(1), &desk));
        assert_eq!(ids(&list), [2]);
    }

    #[test]
    fn news_about_a_window_that_is_already_gone_changes_nothing() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        let mut list = List::read(&desk);
        for news in [News::Made(9), News::Changed(9), News::Wants(9), News::Front(Some(9)), News::Gone(9)] {
            list.hear(news, &desk);
            assert_eq!(ids(&list), [1], "{news:?}");
        }
        assert_eq!(list.front(), None, "the desktop, or a window with no cell, is in front");
    }

    #[test]
    fn a_number_windows_gives_to_a_new_window_is_read_again() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        let mut list = List::read(&desk);
        // It closed and we weren't told, and its number went to another program's window.
        desk.close(1);
        desk.open(1, "c:\\made\\paint.exe", "Paint");
        assert!(list.hear(News::Changed(1), &desk));
        assert_eq!(list.windows()[0].exe, "c:\\made\\paint.exe");
    }

    #[test]
    fn a_check_finds_what_the_news_left_out_and_nothing_else() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        desk.open(2, "c:\\made\\paint.exe", "Paint");
        let mut list = List::read(&desk);
        assert_eq!(list.missed(&desk), []);
        // One closed, two opened, and one that has no cell, all without a word.
        desk.close(1);
        desk.open(3, "c:\\made\\atlas.exe", "Atlas");
        desk.open(4, "c:\\made\\atlas.exe", "Atlas 2");
        desk.open(5, "c:\\made\\hidden.exe", "Hidden");
        desk.change(5, |f, _| f.visible = false);
        let missed = list.missed(&desk);
        assert_eq!(missed, [News::Made(3), News::Made(4), News::Changed(1)]);
        for news in missed { assert!(list.hear(news, &desk)); }
        assert_eq!(ids(&list), [2, 3, 4]);
        assert_eq!(list.missed(&desk), []);
    }

    #[test]
    fn a_window_hidden_without_closing_loses_its_cell_and_gets_it_back() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        desk.open(2, "c:\\made\\paint.exe", "Paint");
        let mut list = List::read(&desk);
        // Moved to another virtual desktop.
        desk.change(1, |f, _| f.cloaked = true);
        assert!(list.hear(News::Changed(1), &desk));
        assert_eq!(ids(&list), [2]);
        desk.change(1, |f, _| f.cloaked = false);
        assert!(list.hear(News::Changed(1), &desk));
        assert_eq!(ids(&list), [2, 1]);
    }

    #[test]
    fn a_flashing_window_wants_him_until_he_looks_at_it() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        desk.open(2, "c:\\made\\paint.exe", "Paint");
        let mut list = List::read(&desk);
        assert!(list.hear(News::Wants(1), &desk));
        assert!(list.wants(1));
        assert!(!list.hear(News::Wants(1), &desk), "told twice, nothing new");
        assert!(!list.hear(News::Wants(2), &desk), "the one in front can't want him");
        assert!(list.hear(News::Front(Some(1)), &desk));
        assert!(!list.wants(1));
        assert_eq!(list.front(), Some(1));
    }

    #[test]
    fn a_window_that_asks_for_its_cell_late_is_found_when_it_comes_forward() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\chat.exe", "Chat");
        desk.change(1, |f, _| f.tool = true);
        let mut list = List::read(&desk);
        assert!(ids(&list).is_empty());
        desk.change(1, |f, _| f.tool = false);
        assert!(list.hear(News::Front(Some(1)), &desk));
        assert_eq!((ids(&list), list.front()), (vec![1], Some(1)));
    }

    #[test]
    fn only_a_change_to_the_list_asks_for_a_redraw() {
        let desk = Made::default();
        let mut list = List::default();
        desk.open(1, "notes.exe", "Note");
        desk.open(2, "paint.exe", "Paint");
        let mut check = |news| {
            let before = list.clone();
            let redraw = list.hear(news, &desk);
            assert_eq!(redraw, list != before, "{news:?}");
        };
        for news in [News::Made(1), News::Front(Some(2)), News::Wants(1), News::Wants(1), News::Sized] {
            check(news);
        }
        desk.change(1, |_, w| w.title = "Edited".into());
        check(News::Wants(1));
        check(News::Front(Some(1)));
        desk.change(1, |_, w| w.title = "Saved".into());
        check(News::Front(Some(1)));
        check(News::Front(Some(1)));
        desk.close(1);
        check(News::Front(Some(1)));
        check(News::Gone(1));
        check(News::Gone(2));
    }

    #[test]
    fn a_title_change_is_news_and_the_same_title_is_not() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "Notes");
        let mut list = List::read(&desk);
        assert!(!list.hear(News::Changed(1), &desk));
        desk.change(1, |_, s| s.title = "Notes: shopping".into());
        assert!(list.hear(News::Changed(1), &desk));
        assert!(!list.hear(News::Sized, &desk));
    }

    #[test]
    fn the_shells_numbers_mean_what_windows_says() {
        assert_eq!(shell_news(1, 7), Some(News::Made(7)));
        assert_eq!(shell_news(2, 7), Some(News::Gone(7)));
        assert_eq!(shell_news(4, 7), Some(News::Front(Some(7))));
        assert_eq!(shell_news(0x8004, 7), Some(News::Front(Some(7))), "a full-screen window came forward");
        assert_eq!(shell_news(4, 0), Some(News::Front(None)));
        assert_eq!(shell_news(5, 123), Some(News::Sized));
        assert_eq!(shell_news(6, 7), Some(News::Changed(7)));
        assert_eq!(shell_news(0x8006, 7), Some(News::Wants(7)));
        assert_eq!(shell_news(8, 0), None, "the keyboard language is nothing to the dock");
    }
}
