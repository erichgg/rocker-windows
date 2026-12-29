//! Undo. Each step is how everything was before a finished change, with a name for the change, so a whole drag
//! is one step and the button can say what it takes back.

const KEEP: usize = 50;

#[derive(Debug)]
pub struct Undo<T> {
    past: Vec<(String, T)>,
}

impl<T> Default for Undo<T> {
    fn default() -> Undo<T> {
        Undo { past: Vec::new() }
    }
}

impl<T: PartialEq> Undo<T> {
    /// Something finished changing: what it was, and how things were before it. A change that ended where it
    /// started isn't a step anyone would notice.
    pub fn changed(&mut self, what: &str, before: T, now: &T) {
        if before != *now {
            self.past.push((what.into(), before));
            if self.past.len() > KEEP {
                self.past.remove(0);
            }
        }
    }

    /// The change the next Undo takes back.
    pub fn next(&self) -> Option<&str> {
        self.past.last().map(|(what, _)| what.as_str())
    }

    pub fn peek(&self) -> Option<&T> {
        self.past.last().map(|(_, was)| was)
    }

    pub fn take(&mut self) -> Option<T> {
        self.past.pop().map(|(_, was)| was)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_back_one_named_change_at_a_time() {
        let mut u = Undo::default();
        assert!(u.next().is_none() && u.take().is_none());
        u.changed("colour", 1, &2);
        u.changed("effect", 2, &2);
        assert_eq!(u.next(), Some("colour"), "nothing changed the second time");
        u.changed("brightness", 2, &3);
        assert_eq!(u.next(), Some("brightness"));
        assert_eq!(u.take(), Some(2));
        assert_eq!(u.next(), Some("colour"));
    }

    #[test]
    fn forgets_the_oldest() {
        let mut u = Undo::default();
        (0..60).for_each(|i| u.changed("colour", i, &-1));
        let mut last = None;
        while let Some(was) = u.take() {
            last = Some(was);
        }
        assert_eq!(last, Some(60 - KEEP as i32));
    }
}
