//! A Windows subscription can outlive the choice that started it.
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct Consent(Mutex<State>);

#[derive(Default)]
struct State {
    generation: usize,
    enabled: bool,
}

impl Consent {
    /// Zero asks Windows to unsubscribe. Each opt-in gets a fresh ticket.
    pub(super) fn turn(&self, on: bool) -> usize {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.enabled = on;
        if !on {
            return 0;
        }
        state.generation = state.generation.wrapping_add(1).max(1);
        state.generation
    }

    pub(super) fn allows(&self, ticket: usize) -> bool {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.enabled && state.generation == ticket
    }

    /// Never hold the lock during a read. Discard a result if the user switched off mid-read.
    pub(super) fn read<T>(&self, ticket: usize, read: impl FnOnce() -> T) -> Option<T> {
        if !self.allows(ticket) {
            return None;
        }
        let result = read();
        self.allows(ticket).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::Consent;

    #[test]
    fn queued_updates_cannot_read_after_revocation() {
        let consent = Consent::default();
        assert!(consent.read(0, || panic!("read before opt-in")).is_none());
        let first = consent.turn(true);
        assert_eq!(consent.read(first, || 42), Some(42));
        assert_eq!(consent.turn(false), 0);
        // No acknowledgement from Windows. The old subscription still sends updates.
        assert!(consent.read(first, || panic!("read while off")).is_none());
        let next = consent.turn(true);
        assert!(consent.read(first, || panic!("stale subscription")).is_none());
        assert_eq!(consent.read(next, || 43), Some(43));
    }

    #[test]
    fn a_read_cannot_cross_an_off_on_cycle() {
        let consent = Consent::default();
        for restart in [false, true] {
            let ticket = consent.turn(true);
            let result = consent.read(ticket, || {
                consent.turn(false);
                if restart {
                    consent.turn(true);
                }
                42
            });
            assert_eq!(result, None);
        }
    }
}
