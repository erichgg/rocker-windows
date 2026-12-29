use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The device isn't plugged in, or nothing on it answered.
    NotFound(String),
    /// The device answered and said no.
    Refused(String),
    /// The device didn't answer in time.
    Timeout(String),
    /// Windows refused the call.
    Windows { what: &'static str, code: u32 },
    /// The request itself can't work.
    Invalid(String),
    /// Not now: a game is running that may mind. It's sent when the game has closed.
    Waiting(String),
    /// The helper didn't reach the wires. Sign-in may try again, even after its first minute.
    RamBusy(String),
    /// The settings file can't be read or written.
    Settings(String),
}

impl Error {
    /// For the memory lights: nothing was sent, so a colour he asked for can still go out by itself later. After any other failure
    /// nobody knows how far it got, and the next colour is his.
    pub fn never_went(&self) -> bool {
        matches!(self, Error::NotFound(_) | Error::Waiting(_) | Error::RamBusy(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::NotFound(s) | Error::Refused(s) | Error::Timeout(s) | Error::Invalid(s) | Error::Waiting(s) | Error::RamBusy(s) | Error::Settings(s) => {
                f.write_str(s)
            }
            Error::Windows { what, code } => {
                write!(f, "{what} failed: {}", std::io::Error::from_raw_os_error(*code as i32))
            }
        }
    }
}

impl std::error::Error for Error {}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}
