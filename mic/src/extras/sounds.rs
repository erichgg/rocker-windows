//! Two short, soft notes for muted, the same two the other way round for on, and a lower pair when something's wrong.
//! They're made here, so there are no sound files. After MicMute's Tones.cs (MIT, see ../../THIRD-PARTY.md).

use std::f32::consts::TAU;
use std::sync::LazyLock;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Muted,
    On,
    Wrong,
}

const RATE: u32 = 44_100;
const HEAD: usize = 44;
/// Quiet: about a tenth of the loudest there is.
const LOUD: f32 = 0.10;

type Notes = &'static [(f32, u32)];

/// Each note's pitch, and how long it is in milliseconds.
fn notes(which: Sound) -> Notes {
    match which {
        Sound::Muted => &[(660.0, 70), (440.0, 110)],
        Sound::On => &[(440.0, 70), (660.0, 110)],
        // Not only lower but longer and three of them, so it's never taken for "muted".
        Sound::Wrong => &[(330.0, 130), (0.0, 60), (330.0, 130), (0.0, 60), (330.0, 200)],
    }
}

/// A whole .wav file, one channel, 16 bits.
fn wav(notes: Notes) -> Vec<u8> {
    let mut data = Vec::new();
    for (pitch, ms) in notes {
        let count = RATE * ms / 1000;
        let soft = RATE * 8 / 1000;
        for i in 0..count {
            let edge = (i.min(count - 1 - i) as f32 / soft as f32).min(1.0);
            let v = LOUD * edge * (TAU * pitch * i as f32 / RATE as f32).sin();
            data.extend(((v * i16::MAX as f32) as i16).to_le_bytes());
        }
    }
    let mut out = Vec::with_capacity(HEAD + data.len());
    let mut put = |bytes: &[u8]| out.extend_from_slice(bytes);
    put(b"RIFF");
    put(&(36 + data.len() as u32).to_le_bytes());
    put(b"WAVEfmt ");
    put(&16u32.to_le_bytes());
    put(&1u16.to_le_bytes()); // plain samples
    put(&1u16.to_le_bytes());
    put(&RATE.to_le_bytes());
    put(&(RATE * 2).to_le_bytes());
    put(&2u16.to_le_bytes());
    put(&16u16.to_le_bytes());
    put(b"data");
    put(&(data.len() as u32).to_le_bytes());
    put(&data);
    out
}

/// Play it and come straight back. One that's still playing is cut off. Err when Windows couldn't.
pub fn play(which: Sound) -> Result<(), String> {
    if crate::fixture_mode() {
        return Ok(());
    }
    // Windows reads them while they play, so they're kept for good.
    static ALL: LazyLock<[Vec<u8>; 3]> = LazyLock::new(|| [Sound::Muted, Sound::On, Sound::Wrong].map(|s| wav(notes(s))));
    let sound = &ALL[which as usize];
    let ok = unsafe { PlaySoundW(PCWSTR(sound.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
    if ok.as_bool() { Ok(()) } else { Err("Windows couldn't play the sound".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(which: Sound) -> Vec<i16> {
        wav(notes(which))[HEAD..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }

    #[test]
    fn the_file_says_how_long_it_really_is() {
        for which in [Sound::Muted, Sound::On, Sound::Wrong] {
            let w = wav(notes(which));
            let number = |at: usize| u32::from_le_bytes(w[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!((&w[..4], &w[8..16], number(4), number(40)), (&b"RIFF"[..], &b"WAVEfmt "[..], w.len() - 8, w.len() - HEAD));
        }
    }

    #[test]
    fn quiet_short_and_without_a_click() {
        for which in [Sound::Muted, Sound::On, Sound::Wrong] {
            let s = samples(which);
            assert!(s.iter().all(|v| v.unsigned_abs() <= (i16::MAX as f32 * LOUD) as u16 + 1), "{which:?} is loud");
            assert!(s.iter().any(|v| v.unsigned_abs() > 2500), "{which:?} can't be heard");
            // A click is a jump. The highest note moves less than this from one sample to the next.
            let jump = s.windows(2).map(|w| w[0].abs_diff(w[1])).max().unwrap();
            assert!(jump < 350 && s[0].abs() < 50 && s.last().unwrap().abs() < 50, "{which:?} jumps by {jump}");
        }
        let ms = |w| samples(w).len() as u32 * 1000 / RATE;
        assert_eq!((ms(Sound::Muted), ms(Sound::On)), (180, 180));
        assert!(ms(Sound::Wrong) > 500);
    }

    #[test]
    fn muted_goes_down_and_on_goes_up() {
        // How often it crosses the middle in each half says which note is higher.
        let rate = |s: &[i16]| s.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count() as f32 / s.len() as f32;
        let halves = |w| {
            let s = samples(w);
            let cut = (RATE * 70 / 1000) as usize;
            (rate(&s[..cut]), rate(&s[cut..]))
        };
        let ((a, b), (c, d)) = (halves(Sound::Muted), halves(Sound::On));
        assert!(a > b * 1.3 && d > c * 1.3, "{a} {b} {c} {d}");
    }
}
