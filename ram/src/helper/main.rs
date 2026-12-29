//! The only part of Desk Control with administrator rights: the lights on the memory sticks, and nothing else.
//!
//!   desk-ram-helper --look [LOG]       only reads, says what it found, and changes no light
//!   desk-ram-helper --colour RRGGBB    every light in one colour, once
//!   desk-ram-helper --off
//!   desk-ram-helper --serve USER PROGRAM...    for Windows, when it starts the service
//!
//! What may go out on the wires is decided in guard.rs, and only there.

mod guard;
mod job;
mod outside;
mod pawn;
mod pipe;
mod service;
#[cfg(test)]
mod fake;

pub use desk_ram::{games, wire};

use job::Job;
use pawn::ThisPc;
use wire::{Answer, Ask, Show};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// println! and eprintln! end the program when whoever was reading has gone, and then the lights would go with it. What it has to
/// say is never worth that.
fn say(mut to: impl std::io::Write, line: &str) {
    let _ = writeln!(to, "{line}");
}

/// When Windows won't keep other programs' code out, it says so and carries on.
fn warn(shut: Result<(), String>) {
    if let Err(why) = shut {
        say(std::io::stderr(), &format!("Carrying on, but {why}."));
    }
}

/// The words after --colour, as one colour for every light. Anything else is None.
fn colour(text: &str) -> Option<Show> {
    let n = u32::from_str_radix(text, 16).ok().filter(|_| text.len() == 6 && text.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let [_, r, g, b] = n.to_be_bytes();
    Some(Show::Colours([[[r, g, b]; wire::LIGHTS]; 2]))
}

fn once(show: Show) -> Result<String, String> {
    let mut job = Job::default();
    match job.run(Ask::Show(show), &mut ThisPc) {
        Answer::Done => {}
        Answer::Game(name) => return Err(format!("{name} is running, so the lights were left alone. Close it and try again")),
        Answer::No(why) | Answer::Busy(why) => return Err(why),
        Answer::Found(_) => unreachable!("that's only for a look"),
    }
    // Ask the sticks what they show now, and say it either way.
    Ok(match job.run(Ask::Find, &mut ThisPc) {
        Answer::Found(seen) => format!("Sent. The sticks say: {}", seen.map(|s| format!("following={} first light={:02X?}", s.direct, s.colours[0])).join(", ")),
        other => format!("Sent, but it couldn't be read back: {other:?}"),
    })
}

fn look(log: Option<&String>) -> Result<String, String> {
    let mut lines = Vec::new();
    let result = job::look(&mut ThisPc, &mut |line| {
        say(std::io::stdout(), &line);
        lines.push(line);
    });
    let end = match &result {
        Ok(()) => "GOOD: it's all as expected. No light was changed.".to_string(),
        Err(why) => format!("STOPPED: {why}"),
    };
    lines.push(end.clone());
    if let Some(path) = log {
        std::fs::write(path, lines.join("\r\n") + "\r\n").map_err(|e| format!("the log couldn't be written to {path}: {e}"))?;
    }
    result.map(|_| end.clone()).map_err(|_| end)
}

fn main() {
    // First in main(), before it reads what it was started with. A library Windows loaded before main() stays: see outside.rs.
    warn(outside::shut());
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let done = match words[..] {
        ["--look"] => look(None),
        ["--look", log] => look(Some(&log.to_string())),
        ["--colour", text] => colour(text).ok_or("a colour is six letters and numbers, like 00DCFF".to_string()).and_then(once),
        ["--off"] => once(Show::Off),
        ["--serve", user, ref programs @ ..] if !programs.is_empty() => {
            service::run(pipe::Allowed { user: user.into(), programs: programs.iter().map(|p| p.to_string()).collect() }).map(|_| String::new())
        }
        _ => Err("use --look [LOG], --colour RRGGBB, or --off".into()),
    };
    match done {
        Ok(text) if text.is_empty() => {}
        Ok(text) => say(std::io::stdout(), &text),
        Err(why) => {
            say(std::io::stderr(), &why);
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// How a test that ran in a program of its own ends. With the usual 0, a name that fits no test would pass too.
    const FINISHED: i32 = 77;

    /// The rest of a test, in a program of its own: `test` again, with its errors going to a pipe. The answer is whether this is
    /// that program, and then it has to end with `finished`.
    pub fn alone(test: &str, reader_gone: bool) -> bool {
        const HERE: &str = "RAM_TEST_ALONE";
        if std::env::var_os(HERE).is_some_and(|name| name == test) {
            return true;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--nocapture"])
            .env(HERE, test)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut errors = child.stderr.take().unwrap();
        let reader = (!reader_gone).then(|| {
            std::thread::spawn(move || {
                let mut said = String::new();
                let _ = std::io::Read::read_to_string(&mut errors, &mut said);
                said
            })
        });
        let from = std::time::Instant::now();
        let until = from + std::time::Duration::from_secs(30);
        let ended = loop {
            if let Some(ended) = child.try_wait().unwrap() {
                break Some(ended);
            }
            if std::time::Instant::now() > until {
                // Then its end of the pipe closes, and the reader ends too.
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let took = from.elapsed();
        let said = reader.map(|r| r.join().unwrap()).unwrap_or_default();
        let end = ended.map_or("was still running, so it was stopped".into(), |e| format!("ended with {:?}", e.code()));
        assert_eq!(ended.and_then(|e| e.code()), Some(FINISHED), "{test} on its own {end} after {took:.1?}. {said}");
        false
    }

    pub fn finished() -> ! {
        std::process::exit(FINISHED)
    }

    #[test]
    fn a_test_on_its_own_that_never_ran_is_a_failure() {
        assert!(std::panic::catch_unwind(|| alone("tests::nothing_has_this_name", false)).is_err());
    }

    #[test]
    fn a_warning_nobody_reads_never_ends_it() {
        if !alone("tests::a_warning_nobody_reads_never_ends_it", true) {
            return;
        }
        // The other side lets go of the pipe right after it starts this, so it can take a moment.
        let gone = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            std::io::Write::write_all(&mut std::io::stderr(), b".").is_err()
        });
        assert!(gone, "the pipe was still read, so this test proves nothing");
        warn(Err("this is only a test".into()));
        finished();
    }

    #[test]
    fn a_colour_is_six_digits_and_nothing_else() {
        assert_eq!(colour("00DCFF"), Some(Show::Colours([[[0, 0xDC, 0xFF]; 8]; 2])));
        ["", "+0DCFF", "00DCF", "00DCFF0", "0x77 1", "GGGGGG"].into_iter().for_each(|t| assert_eq!(colour(t), None, "{t}"));
    }
}
