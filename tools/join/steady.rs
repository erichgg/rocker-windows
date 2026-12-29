//! Keeps what's under the pointer the same while it's being pressed. Slint counts a click only when the button that was
//! pressed is still there as the mouse lets go. The lists here are read again every second or so, and a reading that came in
//! between made the row anew, so the press was lost.
//!
//! Everything another thread shows in the window comes through [`show`], and every list that's read again through [`fill`].

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, EventLoopError, Model, ModelRc, Timer, VecModel, Weak};

/// How long a press can hold news back. A slider or a window that's being dragged gets it after that.
const MOST: Duration = Duration::from_secs(1);

type Job = Box<dyn FnOnce()>;

thread_local! {
    static DOWN: Cell<Option<Instant>> = const { Cell::new(None) };
    static WAITING: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static DRAINING: Cell<bool> = const { Cell::new(false) };
    static BATCH: Cell<u64> = const { Cell::new(0) };
}

/// The left button went down, or came up. Only the window that hears about it calls this.
#[allow(dead_code)]
pub fn pressed(down: bool) {
    if down {
        if !held() { DOWN.set(Some(Instant::now())); }
    } else if DOWN.take().is_some() {
        // The window still has to hear that the button came up.
        Timer::single_shot(Duration::ZERO, catch_up);
    }
}

fn held() -> bool {
    DOWN.get().is_some_and(|at| at.elapsed() < MOST)
}

/// Do what was waiting, in the order it came.
fn catch_up() {
    if held() || DRAINING.replace(true) { return; }
    while let Some(job) = WAITING.with_borrow_mut(VecDeque::pop_front) {
        job();
    }
    DRAINING.set(false);
}

// A timeout from an earlier click must never flush a newer press.
fn timeout(batch: u64) {
    if BATCH.get() != batch || WAITING.with_borrow(VecDeque::is_empty) { return; }
    if let Some(remaining) = DOWN.get().and_then(|at| MOST.checked_sub(at.elapsed())) {
        Timer::single_shot(remaining, move || timeout(batch));
    } else {
        catch_up();
    }
}

fn after_press(job: impl FnOnce() + 'static) {
    let first = !DRAINING.get() && WAITING.with_borrow(VecDeque::is_empty);
    if first && !held() {
        return job();
    }
    WAITING.with_borrow_mut(|w| w.push_back(Box::new(job)));
    if first {
        // Windows keeps the mouse to itself while a window is dragged, so the button can come up without a word.
        let batch = BATCH.get().wrapping_add(1);
        BATCH.set(batch);
        Timer::single_shot(MOST, move || timeout(batch));
    }
}

/// `upgrade_in_event_loop`, but never in the middle of a press.
pub fn show<C: ComponentHandle + 'static>(ui: &Weak<C>, what: impl FnOnce(C) + Send + 'static) -> Result<(), EventLoopError> {
    ui.upgrade_in_event_loop(move |ui| {
        let weak = ui.as_weak();
        after_press(move || {
            if let Some(ui) = weak.upgrade() { what(ui); }
        })
    })
}

/// Give the window this list. The rows that didn't change stay, so nothing under the pointer is made again.
pub fn fill<T: Clone + PartialEq + 'static>(now: ModelRc<T>, items: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if let Some(new) = keep(&now, items) {
        set(new);
    }
}

/// The same, for a list that's set somewhere else. None when the one that's there has it all now.
pub fn keep<T: Clone + PartialEq + 'static>(now: &ModelRc<T>, items: Vec<T>) -> Option<ModelRc<T>> {
    let Some(list) = now.as_any().downcast_ref::<VecModel<T>>() else { return Some(ModelRc::new(VecModel::from(items))) };
    while list.row_count() > items.len() {
        list.remove(list.row_count() - 1);
    }
    for (i, item) in items.into_iter().enumerate() {
        match list.row_data(i) {
            None => list.push(item),
            Some(was) if was != item => list.set_row_data(i, item),
            Some(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn news_waits_for_the_button_to_come_up_and_keeps_its_order() {
        let said = Rc::new(RefCell::new(Vec::new()));
        let say = |n: i32| {
            let said = said.clone();
            move || said.borrow_mut().push(n)
        };
        after_press(say(1));
        assert_eq!(*said.borrow(), [1], "with nothing pressed it goes straight in");
        DOWN.set(Some(Instant::now()));
        after_press(say(2));
        after_press(say(3));
        assert_eq!(*said.borrow(), [1]);
        DOWN.set(None);
        // What comes before the wait is over stays behind the rest.
        after_press(say(4));
        assert_eq!(*said.borrow(), [1]);
        catch_up();
        assert_eq!(*said.borrow(), [1, 2, 3, 4]);
        DOWN.set(Instant::now().checked_sub(MOST));
        after_press(say(5));
        assert_eq!(*said.borrow(), [1, 2, 3, 4, 5], "a drag doesn't hold it for ever");
        DOWN.set(None);
    }

    #[test]
    fn stale_timer_cannot_flush_another_press_and_nested_jobs_stay_in_order() {
        let order = Rc::new(RefCell::new(vec![]));
        let (first, second) = (order.clone(), order.clone());
        pressed(true);
        after_press(move || {
            first.borrow_mut().push(1);
            after_press(move || first.borrow_mut().push(3));
        });
        after_press(move || second.borrow_mut().push(2));
        let batch = BATCH.get();
        DOWN.set(Instant::now().checked_sub(MOST + Duration::from_millis(1)));
        timeout(batch.wrapping_sub(1));
        assert!(order.borrow().is_empty());
        timeout(batch);
        assert_eq!(*order.borrow(), [1, 2, 3]);
        DOWN.set(None);
    }

    #[test]
    fn a_list_that_is_read_again_stays_the_same_list() {
        let first = keep(&ModelRc::default(), vec![1, 2, 3]).expect("there was no list yet");
        for next in [vec![1, 5, 3], vec![1], vec![], vec![7, 8, 9, 10]] {
            assert!(keep(&first, next.clone()).is_none());
            assert_eq!(first.iter().collect::<Vec<_>>(), next);
        }
    }
}
