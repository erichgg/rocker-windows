use super::*;
use crate::fake::{Fake, Fault};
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
    // Every setting there is, with the effect, speed, and direction the chip should get.
    let wave = |back, speed| Show::Wave { back, speed };
    let settings = [
        (wave(false, Speed::Slow), [5, 3, 0]),
        (wave(false, Speed::Normal), [5, 2, 0]),
        (wave(false, Speed::Fast), [5, 1, 0]),
        (wave(true, Speed::Slow), [5, 3, 1]),
        (wave(true, Speed::Normal), [5, 2, 1]),
        (wave(true, Speed::Fast), [5, 1, 1]),
        (Show::Spectrum(Speed::Slow), [4, 3, 0]),
        (Show::Spectrum(Speed::Normal), [4, 2, 0]),
        (Show::Spectrum(Speed::Fast), [4, 1, 0]),
    ];
    for (show, [effect, speed, direction]) in settings {
        let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
        job.run(Ask::Show(CYAN), &mut fake.clone());
        fake.written();
        assert_eq!(job.run(Ask::Show(show), &mut fake.clone()), Answer::Done);
        let one = [(0x8021, effect), (0x8022, speed), (0x8023, direction), (0x80A0, 1), (0x8020, 0), (0x80A0, 1)];
        let both = [0x71, 0x73].iter().flat_map(|&at| one.map(|(r, v)| (at, r, vec![v]))).collect::<Vec<_>>();
        assert_eq!(fake.written(), both, "{show:?}");
        for stick in 0..2 {
            assert_eq!([0x8021, 0x8022, 0x8023].map(|r| fake.register(stick, r)), [effect, speed, direction], "{show:?} on stick {stick}");
        }
        job.run(Ask::Show(CYAN), &mut fake.clone());
        same_as(CYAN, &fake);
    }
}

#[test]
fn a_look_that_finds_another_colour_forgets_the_old_one() {
    let wave = Show::Wave { back: false, speed: Speed::Normal };
    // Each register, on either stick, that another program could have changed.
    let changes = [(CYAN, 0x8100, 99), (CYAN, 0x8117, 99), (CYAN, 0x8020, 0), (Show::Off, 0x8109, 1), (wave, 0x8021, 4), (wave, 0x8020, 1)];
    for (show, register, value) in changes {
        for stick in 0..2 {
            let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
            assert_eq!(job.run(Ask::Show(show), &mut fake.clone()), Answer::Done);
            let all = fake.written();
            // The look finds what's remembered, so the same again still sends nothing.
            assert!(matches!(job.run(Ask::Find, &mut fake.clone()), Answer::Found(_)));
            fake.written();
            assert_eq!(job.run(Ask::Show(show), &mut fake.clone()), Answer::Done);
            assert!(fake.0.borrow().sent.is_empty(), "{show:?} was still there");
            fake.0.borrow_mut().chips[stick].registers.insert(register, value);
            assert!(matches!(job.run(Ask::Find, &mut fake.clone()), Answer::Found(_)));
            assert!(fake.written().is_empty(), "a look never sends the colour by itself");
            assert_eq!(fake.register(stick, register), value);
            assert_eq!(job.run(Ask::Show(show), &mut fake.clone()), Answer::Done);
            assert_eq!(fake.written(), all, "{show:?} with {register:#x} changed on stick {stick}");
        }
    }
}

#[test]
fn nothing_is_opened_while_a_game_runs() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    fake.0.borrow_mut().game = Some("FC27.exe".into());
    for ask in [Ask::Find, Ask::Look, Ask::Show(CYAN), Ask::Show(Show::Off)] {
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
fn a_late_answer_still_has_to_give_the_right_name() {
    for wrong in [false, true] {
        let mut pc = Fake::at([0x77, 0x77]);
        {
            let mut w = pc.0.borrow_mut();
            (w.settle, w.oversleep) = (Duration::from_millis(201), Duration::from_millis(1));
            if wrong {
                // Behind the shared address the other stick's right name hides it.
                w.chips[0].registers.insert(0x1000, b'C');
            }
        }
        let start = pc.0.borrow().now;
        let answer = Job::default().run(Ask::Show(CYAN), &mut pc);
        let took = pc.0.borrow().now - start;
        if wrong {
            let Answer::No(why) = answer else { panic!("took a wrong name") };
            assert!(why.contains("CUDA0"), "{why}");
            assert_eq!(took, Duration::from_millis(201), "it answered after the 200 ms");
            assert_eq!(pc.written(), [(0x77, 0x80F8, vec![1]), (0x77, 0x80F9, vec![0xE2])], "nothing after the move");
        } else {
            assert_eq!(answer, Answer::Done);
            assert_eq!(took, Duration::from_millis(402), "both answered after the 200 ms");
            same_as(CYAN, &pc);
        }
    }
}

#[test]
fn a_new_helper_can_finish_the_second_move_only_after_both_names_match() {
    for wrong in [None, Some(0), Some(1)] {
        let fake = Fake::at([0x71, 0x77]);
        if let Some(i) = wrong {
            fake.0.borrow_mut().chips[i].registers.insert(0x1000, b'C');
        }
        let answer = Job::default().run(Ask::Show(CYAN), &mut fake.clone());
        if wrong.is_some() {
            assert!(matches!(answer, Answer::No(_)));
            assert!(fake.written().is_empty());
        } else {
            assert_eq!(answer, Answer::Done);
            assert_eq!(fake.written()[..2], [(0x77, 0x80F8, vec![3]), (0x77, 0x80F9, vec![0xE6])]);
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
            assert!(matches!(job.run(Ask::Find, &mut reset.clone()), Answer::No(_)), "a look doesn't move them");
            assert!(reset.written().is_empty());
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

// ---- the two rules ----
//
// 1. What the sticks show is known or unknown, in one place (`Job::shown`). Anything that goes wrong makes it unknown, and unknown
//    never leaves out a colour he asked for.
// 2. Nothing is written unless he asked for a colour.
//
// These go through every command, with every one of its messages going wrong in every way, and check both rules after each.

const WAVE_LEFT: Show = Show::Wave { back: true, speed: Speed::Fast };

/// Whether the sticks really show this, from their own registers. Nobody asks them, so nothing can hide it.
fn really(show: Show, fake: &Fake) -> bool {
    (0..2).all(|i| {
        let colours: Stick = std::array::from_fn(|l| [0, 2, 1].map(|part| fake.register(i, COLOURS + 3 * l as u16 + part)));
        shows(&Seen { direct: fake.register(i, DIRECT) == 1, effect: fake.register(i, EFFECT), colours }, show, i)
    })
}

/// One light of the second stick differs, so after CYAN only that one is sent.
fn nearly_cyan() -> Show {
    let Show::Colours(mut two) = CYAN else { unreachable!() };
    two[1][7] = [1, 2, 3];
    Show::Colours(two)
}

fn every_ask() -> [Ask; 7] {
    [Ask::Find, Ask::Look, Ask::Show(CYAN), Ask::Show(nearly_cyan()), Ask::Show(Show::Off), Ask::Show(WAVE_LEFT), Ask::Show(Show::Spectrum(Speed::Slow))]
}

/// Ask, and check what holds after any command, however it went. `real` is false when the wires told a lie on the way.
fn ask_and_check(job: &mut Job, fake: &Fake, ask: Ask, real: bool, case: &str) -> Answer {
    fake.written();
    let answer = job.run(ask, &mut fake.clone());
    let wrote = fake.written();
    if !matches!(ask, Ask::Show(_)) {
        assert!(wrote.is_empty(), "rule 2: a look wrote {wrote:02X?}. {case}");
    }
    match &answer {
        Answer::Done | Answer::Found(_) => {}
        why => assert!(job.shown.is_none(), "rule 1: still known after {why:?}. {case}"),
    }
    if let Some((known, _)) = job.shown.filter(|_| real) {
        assert!(really(known, fake), "rule 1: it's sure of {known:?}, and that isn't there. {case}");
    }
    assert_eq!(fake.0.borrow().open, 0, "the driver was left open. {case}");
    answer
}

/// He asks for each of these next, with a look before it or without. It has to end up on the sticks.
fn the_next_colour_goes(make: &dyn Fn() -> (Fake, Job), asked: Ask, case: &str) {
    let same = if let Ask::Show(show) = asked { show } else { CYAN };
    for (look_first, next) in [(false, CYAN), (true, CYAN), (false, same), (true, same)] {
        let (fake, mut job) = make();
        let case = format!("{case}, then {next:?}, look first: {look_first}");
        if look_first {
            ask_and_check(&mut job, &fake, Ask::Look, true, &case);
        }
        let (unknown, before) = (job.shown.is_none(), fake.0.borrow().raw.len());
        assert_eq!(ask_and_check(&mut job, &fake, Ask::Show(next), true, &case), Answer::Done, "{case}");
        assert!(really(next, &fake), "rule 1: he asked for it, and it isn't there. {case}");
        assert!(!unknown || fake.0.borrow().raw.len() > before, "rule 1: it was unknown, and nothing was sent. {case}");
    }
}

#[test]
fn both_rules_hold_whichever_message_goes_wrong() {
    let mut cases = 0;
    for start in [[0x71, 0x73], [0x77, 0x77], [0x71, 0x77]] {
        for before in [None, Some(CYAN), Some(WAVE_LEFT)] {
            for ask in every_ask() {
                // How far a command gets when nothing goes wrong. The sticks can be back at the start with a colour remembered,
                // as after sleep.
                let ready = || {
                    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
                    if let Some(show) = before {
                        assert_eq!(job.run(Ask::Show(show), &mut fake.clone()), Answer::Done);
                    }
                    for (chip, address) in fake.0.borrow_mut().chips.iter_mut().zip(start) {
                        if chip.address != address {
                            chip.address = address;
                            chip.registers.extend([(0x8020, 0), (0x8021, 5)]);
                        }
                    }
                    (fake, job)
                };
                let (fake, mut job) = ready();
                let first = fake.0.borrow().raw.len();
                job.run(ask, &mut fake.clone());
                let last = fake.0.borrow().raw.len();
                for n in first..last {
                    for fault in [Fault::Lost, Fault::ReplyLost, Fault::Silent, Fault::WrongByte] {
                        let case = format!("{ask:?} from {start:02X?} after {before:?}, message {} of {}: {fault:?}", n - first, last - first);
                        let broken = || {
                            let (fake, mut job) = ready();
                            fake.0.borrow_mut().fault = Some((n, fault));
                            ask_and_check(&mut job, &fake, ask, fault != Fault::WrongByte, &case);
                            fake.0.borrow_mut().fault = None;
                            (fake, job)
                        };
                        the_next_colour_goes(&broken, ask, &case);
                        cases += 1;
                    }
                }
            }
        }
    }
    println!("{cases} faults, each with four next colours");
    assert!(cases > 5000);
}

#[test]
fn both_rules_hold_when_the_command_never_gets_to_the_sticks() {
    type Break = fn(&mut crate::fake::World, bool);
    let breaks: [(&str, Break); 5] = [
        ("busy", |w, on| w.busy = on as u32),
        ("game", |w, on| w.game = on.then(|| "FC27.exe".into())),
        ("the wrong controller", |w, on| w.controller = if on { 0 } else { 0x7A23_8086 }),
        ("no protection", |w, on| w.protected = !on),
        ("another chip's name", |w, on| w.chips[1].registers.extend([(0x1000, if on { b'C' } else { b'A' })])),
    ];
    for start in [[0x71, 0x73], [0x77, 0x77], [0x71, 0x77]] {
        for (what, set) in breaks {
            for ask in every_ask() {
                let case = format!("{ask:?} from {start:02X?} with {what}");
                let broken = || {
                    let (fake, mut job) = (Fake::at(start), Job::default());
                    set(&mut fake.0.borrow_mut(), true);
                    ask_and_check(&mut job, &fake, ask, true, &case);
                    set(&mut fake.0.borrow_mut(), false);
                    (fake, job)
                };
                the_next_colour_goes(&broken, ask, &case);
            }
        }
    }
}

#[test]
fn a_caller_that_never_got_its_answer_gets_the_whole_colour_next_time() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    let all = fake.written();
    job.forget();
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    assert_eq!(fake.written(), all);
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

#[test]
fn delivery_forget_never_opens_and_the_next_pick_is_whole() {
    let (fake, mut job) = (Fake::at([0x71, 0x73]), Job::default());
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    let first = fake.written();
    assert_eq!(job.run(Ask::Forget, &mut fake.clone()), Answer::Done);
    assert_eq!(fake.0.borrow().opened, 1);
    assert!(fake.0.borrow().sent.is_empty());
    assert_eq!(job.run(Ask::Show(CYAN), &mut fake.clone()), Answer::Done);
    assert_eq!(fake.written(), first);
}
