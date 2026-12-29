//! What Desk Control and the helper say to each other. Every message is one of a few fixed ones, always the same length,
//! and none of them can carry an address or a register.

pub type Rgb = [u8; 3];
/// Lights on a stick.
pub const LIGHTS: usize = 8;
/// One stick's colours, from its first light to its last.
pub type Stick = [Rgb; LIGHTS];

pub const SERVICE: &str = "DeskRam";
pub const PIPE: &str = r"\\.\pipe\desk-ram";
pub const ASK_SIZE: usize = 64;
pub const ANSWER_SIZE: usize = 512;
/// What the caller says back once it has read the answer. Without it the helper can't know the answer arrived.
pub const GOT_IT: u8 = 6;
const HEAD: [u8; 3] = [b'R', b'L', 1];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speed {
    Slow,
    Normal,
    Fast,
}

/// What the sticks can be told to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// The two sticks, nearest the processor first.
    Colours([Stick; 2]),
    Off,
    /// The two moving looks the sticks do by themselves, in their own rainbow colours. Nothing is sent while they run.
    Wave { back: bool, speed: Speed },
    Spectrum(Speed),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// What the sticks show, straight after they were sent something.
    Find,
    /// The same, when he opens the page. It has a number of its own because the first helper moves sticks for a Find. That helper
    /// doesn't know this one, so it says no and touches nothing.
    Look,
    /// Drop the last colour without opening the driver. A failed look may never have reached the helper.
    Forget,
    Show(Show),
}

/// What a stick says it's showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// It's following colours from here, not an effect of its own.
    pub direct: bool,
    /// The number of its own effect. It only counts when it isn't direct.
    pub effect: u8,
    pub colours: Stick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Done,
    Found([Seen; 2]),
    /// A game with an anti-cheat is running, so the wires were left alone. It holds the program's name.
    Game(String),
    No(String),
    /// The helper couldn't open the wires yet. No transfer was attempted.
    Busy(String),
}

impl Ask {
    pub fn pack(&self) -> [u8; ASK_SIZE] {
        let mut m = [0; ASK_SIZE];
        m[..3].copy_from_slice(&HEAD);
        match self {
            Ask::Find => m[3] = 1,
            Ask::Look => m[3] = 5,
            Ask::Forget => m[3] = 6,
            Ask::Show(Show::Colours(sticks)) => {
                m[3] = 2;
                m[4..52].copy_from_slice(sticks.as_flattened().as_flattened());
            }
            Ask::Show(Show::Off) => m[3] = 3,
            Ask::Show(Show::Wave { back, speed }) => m[3..7].copy_from_slice(&[4, 1, *speed as u8, *back as u8]),
            Ask::Show(Show::Spectrum(speed)) => m[3..6].copy_from_slice(&[4, 2, *speed as u8]),
        }
        m
    }

    /// None for anything that isn't exactly one of the messages above, down to the unused bytes.
    pub fn read(m: &[u8]) -> Option<Ask> {
        if m.len() != ASK_SIZE || m[..3] != HEAD {
            return None;
        }
        let speed = [Speed::Slow, Speed::Normal, Speed::Fast].get(m[5] as usize).copied();
        let ask = match (m[3], m[4]) {
            (1, _) => Ask::Find,
            (2, _) => Ask::Show(Show::Colours(std::array::from_fn(|s| std::array::from_fn(|l| std::array::from_fn(|c| m[4 + s * 24 + l * 3 + c]))))),
            (3, _) => Ask::Show(Show::Off),
            (4, 1) => Ask::Show(Show::Wave { back: m[6] == 1, speed: speed? }),
            (4, 2) => Ask::Show(Show::Spectrum(speed?)),
            (5, _) => Ask::Look,
            (6, _) => Ask::Forget,
            _ => return None,
        };
        // Packing it again has to give the same bytes, so nothing can be hidden in the ones that aren't used.
        (ask.pack()[..] == *m).then_some(ask)
    }
}

impl Answer {
    pub fn pack(&self) -> Vec<u8> {
        let mut m = HEAD.to_vec();
        let words = |m: &mut Vec<u8>, kind: u8, text: &str| {
            m.push(kind);
            let end = (0..=text.len().min(ANSWER_SIZE - 4)).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
            m.extend(&text.as_bytes()[..end]);
        };
        match self {
            Answer::Done => m.push(1),
            Answer::Found(sticks) => {
                m.push(2);
                for s in sticks {
                    m.extend([s.direct as u8, s.effect]);
                    m.extend(s.colours.as_flattened());
                }
            }
            Answer::Game(name) => words(&mut m, 3, name),
            Answer::No(why) => words(&mut m, 4, why),
            Answer::Busy(why) => words(&mut m, 5, why),
        }
        m
    }

    pub fn read(m: &[u8]) -> Option<Answer> {
        let (head, rest) = m.split_at_checked(4)?;
        if head[..3] != HEAD {
            return None;
        }
        let words = || String::from_utf8_lossy(rest).into_owned();
        Some(match head[3] {
            1 if rest.is_empty() => Answer::Done,
            2 if rest.len() == 52 => Answer::Found(std::array::from_fn(|s| {
                let one = &rest[s * 26..][..26];
                Seen { direct: one[0] == 1, effect: one[1], colours: std::array::from_fn(|l| std::array::from_fn(|c| one[2 + l * 3 + c])) }
            })),
            3 => Answer::Game(words()),
            4 => Answer::No(words()),
            5 => Answer::Busy(words()),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_kind() -> Vec<Ask> {
        let colours = std::array::from_fn(|s| std::array::from_fn(|l| std::array::from_fn(|c| (s * 100 + l * 3 + c) as u8)));
        let mut all = vec![Ask::Find, Ask::Look, Ask::Forget, Ask::Show(Show::Off), Ask::Show(Show::Colours(colours))];
        for speed in [Speed::Slow, Speed::Normal, Speed::Fast] {
            all.push(Ask::Show(Show::Spectrum(speed)));
            all.extend([true, false].map(|back| Ask::Show(Show::Wave { back, speed })));
        }
        all
    }

    #[test]
    fn every_message_arrives_as_it_was_sent() {
        every_kind().into_iter().for_each(|a| assert_eq!(Ask::read(&a.pack()), Some(a)));
        let seen = Seen { direct: true, effect: 5, colours: [[1, 2, 3]; 8] };
        let found = [seen, Seen { direct: false, ..seen }];
        for a in [Answer::Done, Answer::Found(found), Answer::Game("FC27.exe".into()), Answer::No("why".into()), Answer::Busy("later".into())] {
            assert_eq!(Answer::read(&a.pack()), Some(a));
        }
        assert!(Answer::No("é".repeat(600)).pack().len() <= ANSWER_SIZE);
    }

    #[test]
    fn anything_else_is_refused() {
        for a in every_kind() {
            let good = a.pack();
            assert_eq!(Ask::read(&good[..63]), None, "short");
            assert_eq!(Ask::read(&[&good[..], &[0]].concat()), None, "long");
            // Every byte outside a colour, set to every value: it's either refused or another whole message.
            for (at, value) in (0..64).flat_map(|at| (0..=255).map(move |v| (at, v))) {
                let mut m = good;
                m[at] = value;
                assert!(Ask::read(&m).is_none_or(|a| a.pack() == m));
            }
        }
        for command in (0..=255).filter(|c| !(1..=6).contains(c)) {
            let mut m = Ask::Find.pack();
            m[3] = command;
            assert_eq!(Ask::read(&m), None, "command {command}");
        }
    }
}
