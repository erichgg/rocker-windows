//! One test for each rule. The numbers are written out again here on purpose, from the receipt, so a slip in the guard's own
//! list can't agree with itself.

use super::*;
use crate::fake::{Fake, PLACES};

/// A guard whose two sticks, and the shared address, have all been checked.
fn all_checked(fake: &Fake) -> Guard<Fake> {
    let mut g = fake.guard();
    for at in PLACES {
        g.counted.push(at);
        g.named.push(at);
    }
    g
}

#[test]
fn rule_1_only_three_addresses_exist() {
    assert_eq!(PLACES.map(Place::address), [0x71, 0x73, 0x77]);
    // Whatever is asked of it, in any state, nothing leaves for anywhere else.
    for start in [[0x71, 0x73], [0x77, 0x77], [0x71, 0x77], [0x50, 0x48]] {
        let fake = Fake::at(start);
        let mut pc = fake.clone();
        for ask in [crate::wire::Ask::Find, crate::wire::Ask::Show(crate::wire::Show::Off)] {
            let _ = crate::job::Job::default().run(ask, &mut pc);
        }
        assert!(fake.0.borrow().sent.iter().all(|(at, _)| [0x71, 0x73, 0x77].contains(at)));
    }
}

#[test]
fn rule_2_nothing_is_touched_when_write_protection_is_off() {
    let fake = Fake::at([0x71, 0x73]);
    fake.0.borrow_mut().protected = false;
    let why = Guard::new(fake.clone(), &[], For::Colour).err().unwrap();
    assert!(why.contains("SPD Write Disable is off"), "{why}");
    assert!(fake.0.borrow().sent.is_empty());
}

#[test]
fn nothing_is_touched_on_another_controller() {
    let fake = Fake::at([0x71, 0x73]);
    fake.0.borrow_mut().controller = 0x7A24_8086;
    assert!(Guard::new(fake.clone(), &[], For::Colour).is_err());
    assert!(fake.0.borrow().sent.is_empty());
}

#[test]
fn rule_4_a_chip_that_does_not_count_to_15_is_only_ever_read() {
    for at in PLACES {
        let fake = Fake::at([0x01, 0x02]);
        fake.0.borrow_mut().stranger = Some(at.address());
        let mut g = fake.guard();
        assert!(!g.is_light_chip(at).unwrap());
        assert!(g.check_name(at).is_err());
        assert!(g.write(at, DIRECT, &[1]).is_err() && g.read(at, DIRECT).is_err());
        let sent = &fake.0.borrow().sent;
        assert!(sent.iter().all(|(_, w)| matches!(w, What::Listen | What::Read(0xA0..=0xAF))), "{sent:?}");
        assert_eq!(sent.len(), 2, "it stops at the first wrong answer");
    }
}

#[test]
fn rule_5_only_the_one_chip_by_name() {
    let fake = Fake::at([0x71, 0x73]);
    fake.0.borrow_mut().chips[0].registers.insert(0x1004, b'9');
    let mut g = fake.guard();
    assert!(g.is_light_chip(Place::First).unwrap());
    let why = g.check_name(Place::First).unwrap_err();
    assert!(why.contains("AUDA9-E6K5-0101"), "{why}");
    assert!(g.write(Place::First, DIRECT, &[1]).is_err());
    assert!(fake.written().is_empty());
}

#[test]
fn a_name_does_not_stand_in_for_counting() {
    let fake = Fake::at([0x71, 0x73]);
    let mut g = Guard::new(fake.clone(), &[Place::First], For::Colour).unwrap();
    assert!(g.write(Place::First, DIRECT, &[1]).is_err(), "it was named in an earlier command, but hasn't counted in this one");
    assert!(g.is_light_chip(Place::First).unwrap());
    g.write(Place::First, DIRECT, &[1]).unwrap();
}

/// Every register there is, with every value: only the receipt's list gets out.
#[test]
fn only_the_listed_registers_and_values_can_be_written() {
    let mut allowed = 0;
    for (at, register) in PLACES.into_iter().flat_map(|p| (0..=u16::MAX).map(move |r| (p, r))) {
        for value in 0..=255u8 {
            let listed = match (at.address(), register) {
                (0x77, 0x80F8) => value == 1 || value == 3,
                (0x77, 0x80F9) => value == 0x71 * 2 || value == 0x73 * 2,
                (0x77, _) => false,
                (_, 0x8020 | 0x8023) => value < 2,
                (_, 0x8021) => value == 4 || value == 5,
                (_, 0x8022) => value < 5,
                (_, 0x80A0) => value == 1,
                _ => false,
            };
            assert_eq!(may_write(at, register, &[value]), listed, "{value:#x} to {register:#x} at {at:?}");
            allowed += listed as u32;
        }
        // Three at once is for a whole light, and must end inside the eight.
        let light = at != Place::Start && (0x8100..0x8118).contains(&register) && (register - 0x8100) % 3 == 0;
        assert_eq!(may_write(at, register, &[1, 2, 3]), light, "{register:#x} at {at:?}");
        for wrong in [&[][..], &[0; 2], &[0; 4], &[0; 32]] {
            assert!(!may_write(at, register, wrong));
        }
    }
    assert_eq!(allowed, 4 + 2 * (2 + 2 + 2 + 5 + 1));
}

#[test]
fn a_refused_write_never_reaches_the_wires() {
    let fake = Fake::at([0x71, 0x73]);
    let mut g = all_checked(&fake);
    for (at, register, byte) in [(Place::First, APPLY, 0xAA), (Place::First, 0x8160, 1), (Place::First, SLOT, 1), (Place::Start, COLOURS, 1), (Place::Start, MOVE_TO, 0xA0)] {
        assert!(g.write(at, register, &[byte]).is_err());
        assert!(g.write(at, register, &[byte; 2]).is_err());
    }
    assert!(g.read(Place::Start, DIRECT).is_err() && g.read(Place::First, 0x1C00).is_err());
    assert!(fake.0.borrow().sent.is_empty(), "not even the register's number");
}

#[test]
fn nothing_ever_saves_for_good() {
    assert!((0..=u16::MAX).all(|r| PLACES.iter().all(|&p| !may_write(p, r, &[0xAA]))));
}

#[test]
fn sticks_move_once_each_and_only_from_the_start() {
    let fake = Fake::at([0x77, 0x77]);
    let mut g = fake.guard();
    assert!(g.prove_sticks().unwrap());
    assert_eq!(g.named(), &Place::STICKS);
    assert!(g.proven(Place::Start).is_err());
    assert_eq!(fake.0.borrow().chips.iter().map(|c| c.address).collect::<Vec<_>>(), [0x71, 0x73]);
    assert_eq!(fake.written(), [(0x77, 0x80F8, vec![1]), (0x77, 0x80F9, vec![0xE2]), (0x77, 0x80F8, vec![3]), (0x77, 0x80F9, vec![0xE6])]);
    // Something in the way stops it before anything is written.
    let fake = Fake::at([0x77, 0x77]);
    fake.0.borrow_mut().stranger = Some(0x71);
    assert!(fake.guard().prove_sticks().is_err());
    assert!(fake.written().is_empty());
}

#[test]
fn a_lost_reply_cancels_the_old_proof_and_never_repeats_a_completed_move() {
    for to in Place::STICKS {
        let fake = Fake::at([0x77, 0x77]);
        fake.0.borrow_mut().lose_move_reply = Some(to.address());
        let mut g = fake.guard();
        assert!(g.prove_sticks().unwrap_err().contains("lost the reply"));
        assert!(g.proven(Place::Start).is_err() && g.proven(to).is_err());
        assert_eq!(fake.0.borrow().sent.last(), Some(&(0x77, What::Write(to.address() << 1))));
        let mut next = fake.guard();
        next.prove_sticks().unwrap();
        assert_eq!(next.named(), &Place::STICKS);
        assert_eq!(fake.written(), [(0x77, 0x80F8, vec![1]), (0x77, 0x80F9, vec![0xE2]), (0x77, 0x80F8, vec![3]), (0x77, 0x80F9, vec![0xE6])]);
    }
}

#[test]
fn a_look_can_write_nothing_even_to_a_chip_it_knows() {
    let fake = Fake::at([0x71, 0x73]);
    let mut g = Guard::new(fake.clone(), &[], For::Look).unwrap();
    g.prove_sticks().unwrap();
    assert_eq!(g.read(Place::First, EFFECT), Ok(5));
    for at in crate::fake::PLACES {
        for (register, bytes) in [(DIRECT, &[1][..]), (APPLY, &[1]), (EFFECT, &[5]), (SLOT, &[1]), (MOVE_TO, &[0xE2]), (COLOURS, &[1, 2, 3])] {
            assert_eq!(g.write(at, register, bytes), Err("a look may not write anything".into()));
        }
    }
    assert!(fake.written().is_empty());
}
