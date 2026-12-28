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
        Answer::Found(_) => unreachable!("that's only for Find"),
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
        println!("{line}");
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
        Ok(text) => println!("{text}"),
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_is_six_digits_and_nothing_else() {
        assert_eq!(colour("00DCFF"), Some(Show::Colours([[[0, 0xDC, 0xFF]; 8]; 2])));
        ["", "+0DCFF", "00DCF", "00DCFF0", "0x77 1", "GGGGGG"].into_iter().for_each(|t| assert_eq!(colour(t), None, "{t}"));
    }
}
