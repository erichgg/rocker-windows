use super::*;
use crate::fake::Fake;
use crate::guard::What;

const CYAN: Show = Show::Colours([[[0, 0xDC, 0xFF]; 8]; 2]);

fn same_as(show: Show, fake: &Fake) {
    let Answer::Found(seen) = Job::default().run(Ask::Find, &mut fake.clone()) else { panic!("not found") };
    for (i, s) in seen.iter().enumerate() {
        assert_eq!((s.direct, Some(s.colours)), (true, colours(show, i)));
    }
}

#[test]
fn a_colour_goes_on_and_off_and_reads_back() {
    for start in [[0x71, 0x73], [0x77, 0x77]] {
        let (fake, mut job) = (Fake::at(start), Job::default());
        assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
        // The chip wants red, blue, green.
        assert_eq!([0, 1, 2].map(|i| fake.register(1, 0x8115 + i)), [0, 0xFF, 0xDC]);
        same_as(CYAN, &fake);
        assert_eq!(job.run(Ask::Show(Show::Off), &mut fake.clone()), Answer::Done);
        same_as(Show::Off, &fake);
    }
}

#[test]
fn each_light_can_have_its_own_colour() {
    let each = Show::Colours(std::array::from_fn(|s| std::array::from_fn(|l| [s as u8, l as u8, 9])));
    let fake = Fake::at([0x71, 0x73]);
    assert_eq!(Job::default().run(Ask::Show(each), &mut fake.clone()), Answer::Done);
    same_as(each, &fake);
}

#[test]
fn a_colour_is_only_sent_when_it_changes() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    job.run(Ask::Show(CYAN), &mut fake.clone());
    assert_eq!(fake.written().len(), 2 * (2 + 8));
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    assert!(fake.0.borrow().sent.is_empty());
    assert_eq!(fake.0.borrow().opened, 1, "the driver wasn't opened for the same colour");
    let Show::Colours(mut two) = CYAN else { unreachable!() };
    two[1][7] = [1, 2, 3];
    job.run(Ask::Show(Show::Colours(two)), &mut fake.clone());
    assert_eq!(fake.written(), [(0x73, 0x8115, vec![1, 3, 2])], "one light changed");
}

#[test]
fn the_moving_looks_are_the_chips_own() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    job.run(Ask::Show(CYAN), &mut fake.clone());
    fake.written();
    job.run(Ask::Show(Show::Wave { back: true, speed: Speed::Slow }), &mut fake.clone());
    let one = [(0x8021, 5), (0x8022, 3), (0x8023, 1), (0x80A0, 1), (0x8020, 0), (0x80A0, 1)];
    let both = [0x71, 0x73].iter().flat_map(|&at| one.map(|(r, v)| (at, r, vec![v]))).collect::<Vec<_>>();
    assert_eq!(fake.written(), both);
    job.run(Ask::Show(CYAN), &mut fake.clone());
    same_as(CYAN, &fake);
}

#[test]
fn nothing_is_opened_while_a_game_runs() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    fake.0.borrow_mut().game = Some("FC27.exe".into());
    for ask in [Ask::Find, Ask::Show(CYAN), Ask::Show(Show::Off)] {
        assert_eq!(job.run(ask, &mut fake.clone()), Answer::Game("FC27.exe".into()));
    }
    assert!(look(&mut fake.clone(), &mut |_| ()).is_err());
    assert_eq!(fake.0.borrow().opened, 0);
}

#[test]
fn the_driver_is_closed_after_every_command_even_a_failed_one() {
    let messages = {
        let fake = Fake::at([0x77, 0x77]);
        Job::default().run(Ask::Show(CYAN), &mut fake.clone());
        fake.0.borrow().sent.len()
    };
    for n in 0..messages {
        let (fake, mut job) = (Fake::at([0x77, 0x77]), Job::default());
        fake.0.borrow_mut().fails_after = Some(n);
        assert!(matches!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::No(_)), "broken after {n}");
        assert_eq!(fake.0.borrow().sent.len(), n + 1, "it stops there, and doesn't try again");
        assert_eq!(fake.0.borrow().open, 0);
        assert!(job.shown.is_none(), "a colour that got halfway isn't taken for shown");
        fake.0.borrow_mut().sent.pop(); // The failed attempt was recorded, but never reached the chip.
        fake.0.borrow_mut().fails_after = None;
        assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done, "next request after message {n}");
        let moves: Vec<_> = fake.written().into_iter().filter(|(_, r, _)| *r == 0x80F9).collect();
        assert_eq!(moves, [(0x77, 0x80F9, vec![0xE2]), (0x77, 0x80F9, vec![0xE6])], "after message {n}");
        same_as(CYAN, &fake);
    }
}

#[test]
fn the_old_colour_is_sent_again_after_a_new_one_failed_halfway() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    let sent = fake.0.borrow().sent.len();
    fake.0.borrow_mut().fails_after = Some(sent + 45); // somewhere in the first stick's lights
    assert!(matches!(job.run(Ask::Show(Show::Off), &mut fake.clone()), Answer::No(_)));
    assert_ne!(fake.register(0, 0x8102), 0xDC, "it did get halfway");
    fake.0.borrow_mut().fails_after = None;
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    same_as(CYAN, &fake);
}

#[test]
fn a_missing_stick_or_an_unexpected_move_never_gets_a_colour() {
    for start in [[0x71, 0x01], [0x01, 0x73], [0x77, 0x73], [0x77, 0x01], [0x01, 0x02]] {
        let fake = Fake::at(start);
        assert!(matches!(Job::default().run(Ask::Show(CYAN), &mut fake.clone()), Answer::No(_)), "{start:02X?}");
        let writes = fake.written();
        assert!(writes.iter().all(|(at, ..)| *at == 0x77), "no colour was set");
        if start.contains(&0x73) {
            assert!(writes.is_empty(), "Rocker never moves the second stick first");
        }
    }
}

#[test]
fn only_opening_the_controller_can_ask_for_a_retry() {
    let mut pc = Fake::at([0x71, 0x73]);
    let mut job = Job::default();
    pc.0.borrow_mut().busy = 3;
    for _ in 0..3 {
        assert!(matches!(job.run(Ask::Show(CYAN), &mut pc), Answer::Busy(_)));
        assert!(pc.0.borrow().sent.is_empty());
    }
    assert_eq!(job.run(Ask::Show(CYAN), &mut pc), Answer::Done);
    assert_eq!(pc.written().len(), 20);
    for wrong_controller in [true, false] {
        let mut bad = Fake::at([0x71, 0x73]);
        if wrong_controller {
            bad.0.borrow_mut().controller = 0;
        } else {
            bad.0.borrow_mut().protected = false;
        }
        assert!(matches!(Job::default().run(Ask::Show(CYAN), &mut bad), Answer::No(_)));
        assert!(bad.0.borrow().sent.is_empty());
    }
}

#[test]
fn a_slow_move_repeats_only_listens_at_the_destination() {
    let mut pc = Fake::at([0x77, 0x77]);
    pc.0.borrow_mut().settle = Duration::from_millis(30);
    let start = pc.0.borrow().now;
    assert_eq!(Job::default().run(Ask::Show(CYAN), &mut pc), Answer::Done);
    assert_eq!(pc.0.borrow().now - start, Duration::from_millis(60));
    for to in [0x71, 0x73] {
        let sent = &pc.0.borrow().sent;
        let after = 1 + sent.iter().position(|&m| m == (0x77, What::Write(to << 1))).unwrap();
        assert_eq!(&sent[after..after + 7], &[(to, What::Listen); 7]);
        assert_eq!(sent[after + 7], (to, What::Read(0xA0)));
    }
    assert_eq!(pc.written().iter().filter(|(_, r, _)| *r == 0x80F9).count(), 2);
    same_as(CYAN, &pc);
}

#[test]
fn a_silent_destination_stops_at_the_deadline_and_a_later_command_can_resume() {
    let mut pc = Fake::at([0x77, 0x77]);
    let mut job = Job::default();
    let start = pc.0.borrow().now;
    pc.0.borrow_mut().settle = Duration::from_secs(60);
    assert!(matches!(job.run(Ask::Show(CYAN), &mut pc), Answer::No(_)));
    assert_eq!(pc.0.borrow().now - start, Duration::from_millis(200));
    assert_eq!(pc.0.borrow().sent.last(), Some(&(0x71, What::Listen)));
    assert_eq!(pc.written(), [(0x77, 0x80F8, vec![1]), (0x77, 0x80F9, vec![0xE2])]);
    assert_eq!(pc.0.borrow().open, 0);
    pc.0.borrow_mut().now += Duration::from_secs(60);
    pc.0.borrow_mut().settle = Duration::ZERO;
    assert_eq!(job.run(Ask::Show(CYAN), &mut pc), Answer::Done);
    assert_eq!(&pc.written()[..2], &[(0x77, 0x80F8, vec![3]), (0x77, 0x80F9, vec![0xE6])]);
    same_as(CYAN, &pc);
}

#[test]
fn a_new_helper_can_finish_the_second_move_only_after_both_names_match() {
    for wrong in [None, Some(0), Some(1)] {
        let fake = Fake::at([0x71, 0x77]);
        if let Some(i) = wrong {
            fake.0.borrow_mut().chips[i].registers.insert(0x1000, b'C');
        }
        let answer = Job::default().run(Ask::Find, &mut fake.clone());
        if wrong.is_some() {
            assert!(matches!(answer, Answer::No(_)));
            assert!(fake.written().is_empty());
        } else {
            assert!(matches!(answer, Answer::Found(_)));
            assert_eq!(fake.written(), [(0x77, 0x80F8, vec![3]), (0x77, 0x80F9, vec![0xE6])]);
        }
    }
}

#[test]
fn an_acknowledged_move_that_did_nothing_stops_before_the_next_slot() {
    let fake = Fake::at([0x77, 0x77]);
    fake.0.borrow_mut().chips[0].slot = 0;
    assert!(matches!(Job::default().run(Ask::Show(CYAN), &mut fake.clone()), Answer::No(_)));
    assert_eq!(fake.written(), [(0x77, 0x80F8, vec![1]), (0x77, 0x80F9, vec![0xE2])]);
}

#[test]
fn a_shared_answer_cannot_name_either_chip_after_the_move() {
    // 'A' & 'C' reads as 'A' until the responders separate. Also start with old names on file.
    for i in 0..2 {
        let fake = Fake::at([0x71, 0x73]);
        let mut job = Job::default();
        assert!(matches!(job.run(Ask::Find, &mut fake.clone()), Answer::Found(_)));
        for chip in &mut fake.0.borrow_mut().chips { chip.address = 0x77; }
        fake.0.borrow_mut().chips[i].registers.insert(0x1000, b'C');
        let Answer::No(why) = job.run(Ask::Show(CYAN), &mut fake.clone()) else { panic!("accepted chip {i}") };
        assert!(why.contains("CUDA0"), "{why}");
        assert_eq!(fake.written(), [(0x77, 0x80F8, vec![1]), (0x77, 0x80F9, vec![0xE2])]);
        assert!(matches!(job.run(Ask::Find, &mut fake.clone()), Answer::No(_)));
        assert!(fake.written().is_empty(), "a failed move must not leave trusted names behind");
    }
}

#[test]
fn remapping_drops_the_old_colour_even_during_readback() {
    for read_first in [false, true] {
        let mut job = Job::default();
        let old = Fake::at([0x71, 0x73]);
        assert_eq!(job.run(Ask::Show(CYAN), &mut old.clone()), Answer::Done);
        let reset = Fake::at([0x77, 0x77]);
        if read_first {
            assert!(matches!(job.run(Ask::Find, &mut reset.clone()), Answer::Found(_)));
        }
        let next = if read_first { CYAN } else { Show::Off };
        assert_eq!(job.run(Ask::Show(next), &mut reset.clone()), Answer::Done);
        same_as(next, &reset);
    }
}

#[test]
fn looking_only_reads() {
    let mut lines = Vec::new();
    for (start, good) in [([0x71, 0x73], true), ([0x77, 0x77], true), ([0x71, 0x01], false), ([0x01, 0x02], false)] {
        let fake = Fake::at(start);
        assert_eq!(look(&mut fake.clone(), &mut |l| lines.push(l)).is_ok(), good, "{start:02X?}");
        assert!(fake.0.borrow().sent.iter().all(|(_, w)| matches!(w, What::Listen | What::Read(0xA0..=0xAF))));
        assert_eq!(fake.0.borrow().open, 0);
    }
    let stranger = Fake::at([0x71, 0x73]);
    stranger.0.borrow_mut().stranger = Some(0x77); // as in 2023
    assert!(look(&mut stranger.clone(), &mut |l| lines.push(l)).is_ok());
    assert!(lines.last().unwrap().contains("already"));
    let off = Fake::at([0x71, 0x73]);
    off.0.borrow_mut().protected = false;
    assert!(look(&mut off.clone(), &mut |_| ()).is_err());
}

/// The numbers for JOIN.md. The made-up wires are as slow as real ones at their full speed.
#[test]
fn how_long_a_colour_takes() {
    let fake = Fake::at([0x77, 0x77]);
    fake.0.borrow_mut().slow = true;
    let mut job = Job::default();
    let mut time = |what: &str, ask| {
        let (from, before) = (Instant::now(), fake.0.borrow().sent.len());
        assert!(!matches!(job.run(ask, &mut fake.clone()), Answer::No(_)));
        println!("{what}: {:.1} ms, {} messages", from.elapsed().as_secs_f32() * 1000.0, fake.0.borrow().sent.len() - before);
    };
    time("the first after the power was off", Ask::Show(CYAN));
    time("the next colour", Ask::Show(Show::Colours([[[9, 9, 9]; 8]; 2])));
    time("the same colour again", Ask::Show(Show::Colours([[[9, 9, 9]; 8]; 2])));
    time("off", Ask::Show(Show::Off));
    time("the wave", Ask::Show(Show::Wave { back: false, speed: Speed::Normal }));
    time("reading it all back", Ask::Find);
}
