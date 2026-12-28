//! Reading and writing the mouse's own memory. Reading is always safe. Writing is permanent, so it goes
//! through a plan that was shown first, a dated copy, a byte-for-byte read-back, and a way back.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;

use crate::error::{Error, Result, hex, unhex};
use crate::mouse::{Mode, Mouse, ONBOARD};
use crate::onboard::{self, Choices, Limits, Profile};

/// Everything in the mouse's profile memory. The same JSON shape as desk.py's backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub slots: u8,
    pub button_count: u8,
    pub sector_size: u16,
    pub directory: String,
    pub profiles: Vec<StoredProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProfile {
    pub sector: u16,
    pub enabled: bool,
    pub rate_hz: Option<u16>,
    pub dpi_levels: Vec<u16>,
    pub default_dpi: Option<u16>,
    pub buttons: Vec<String>,
    pub raw: String,
}

impl StoredProfile {
    pub fn bytes(&self) -> Result<Vec<u8>> {
        unhex(&self.raw).ok_or_else(|| Error::Invalid(format!("the copy of profile {} isn't readable", self.sector)))
    }
}

impl Memory {
    /// One space of indent, like desk.py writes it.
    pub fn to_json(&self) -> String {
        let mut out = Vec::new();
        let style = serde_json::ser::PrettyFormatter::with_indent(b" ");
        self.serialize(&mut serde_json::Serializer::with_formatter(&mut out, style)).expect("plain data");
        String::from_utf8(out).expect("JSON is UTF-8")
    }
}

/// One sector, before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectorChange {
    pub sector: u16,
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

/// A write that's been worked out but not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Only the sectors that differ.
    pub changes: Vec<SectorChange>,
    /// What the mouse should say afterwards, running from its own memory: its DPI, which can be any of these,
    /// and its polling rate.
    pub expect: Option<(Vec<u16>, u16)>,
}

impl Plan {
    fn new(all: Vec<SectorChange>, expect: Option<(Vec<u16>, u16)>) -> Plan {
        Plan { changes: all.into_iter().filter(|c| c.before != c.after).collect(), expect }
    }
}

impl Mouse {
    /// (profile slots, buttons, bytes in a sector)
    fn memory_shape(&self) -> Result<(u8, u8, u16)> {
        let d = self.feature(ONBOARD, 0, &[])?;
        Ok((d[3], d[5], u16::from_be_bytes([d[7], d[8]])))
    }

    pub fn read_sector(&self, sector: u16, size: u16) -> Result<Vec<u8>> {
        let size = size as usize;
        let [hi, lo] = sector.to_be_bytes();
        let mut data = Vec::with_capacity(size);
        while data.len() < size {
            // Reads are always 16 bytes, so the last one starts early and overlaps.
            let at = data.len().min(size - 16);
            let chunk = self.feature(ONBOARD, 5, &[hi, lo, (at >> 8) as u8, at as u8])?;
            data.extend_from_slice(&chunk[data.len() - at..16]);
        }
        Ok(data)
    }

    pub fn read_memory(&self) -> Result<Memory> {
        let (slots, button_count, sector_size) = self.memory_shape()?;
        if button_count as usize != onboard::BUTTONS.len() || sector_size < 64 {
            return Err(Error::Invalid("Rocker doesn’t support this mouse profile format".into()));
        }
        let directory = self.read_sector(0, sector_size)?;
        let mut profiles = Vec::new();
        for entry in directory.chunks(4).take(slots as usize) {
            let sector = u16::from_be_bytes([entry[0], entry[1]]);
            if sector == 0xFFFF || sector == 0 {
                break;
            }
            let raw = self.read_sector(sector, sector_size)?;
            let p = Profile::read(&raw);
            profiles.push(StoredProfile {
                sector,
                enabled: entry[2] == 1,
                rate_hz: p.rate,
                dpi_levels: p.levels,
                default_dpi: p.default_dpi,
                buttons: p.buttons.iter().map(|b| hex(&b.0)).collect(),
                raw: hex(&raw),
            });
        }
        Ok(Memory { slots, button_count, sector_size, directory: hex(&directory), profiles })
    }

    /// PERMANENT. Only `store` below calls this. The write calls aren't retried: sending a piece twice
    /// would shift everything after it.
    fn write_sector(&self, sector: u16, data: &[u8]) -> Result<()> {
        let index = self.index(ONBOARD)?;
        let [hi, lo] = sector.to_be_bytes();
        let [size_hi, size_lo] = (data.len() as u16).to_be_bytes();
        self.call_once(index, 6, &[hi, lo, 0, 0, size_hi, size_lo])?;
        for piece in data.chunks(16) {
            self.call_once(index, 7, piece)?;
        }
        self.call_once(index, 8, &[]).map(|_| ())
    }

    fn limits(&self) -> Result<Limits> {
        Ok(Limits { rates: self.rates()?, dpi: self.dpi_range()? })
    }
}

/// Every enabled profile locked to one speed: all five levels the same, so no button can change it.
pub fn plan_one_speed(mouse: &Mouse, dpi: u16, rate: u16) -> Result<Plan> {
    let (memory, limits) = (mouse.read_memory()?, mouse.limits()?);
    let changes = memory.profiles.iter().filter(|p| p.enabled).map(|p| {
        let before = p.bytes()?;
        Ok(SectorChange { sector: p.sector, after: onboard::one_speed(&before, dpi, rate, &limits)?, before })
    });
    Ok(Plan::new(changes.collect::<Result<_>>()?, Some((vec![dpi], rate))))
}

/// Change the first profile, the one the mouse starts on.
pub fn plan_change(mouse: &Mouse, edit: impl FnOnce(&[u8], &Limits) -> Result<Vec<u8>>) -> Result<Plan> {
    let (memory, limits) = (mouse.read_memory()?, mouse.limits()?);
    let first = memory.profiles.first().ok_or_else(|| Error::Invalid("the mouse has no stored profiles".into()))?;
    let before = first.bytes()?;
    let after = edit(&before, &limits)?;
    let expect = Profile::read(&after);
    let expect = expect.default_dpi.map(|d| vec![d]).zip(expect.rate);
    Ok(Plan::new(vec![SectorChange { sector: first.sector, before, after }], expect))
}

/// What he changed in the window, in every enabled profile, so switching profile doesn't lose it.
pub fn plan_choices(mouse: &Mouse, was: &Choices, now: &Choices) -> Result<Plan> {
    let (memory, limits) = (mouse.read_memory()?, mouse.limits()?);
    let changes = memory.profiles.iter().filter(|p| p.enabled).map(|p| {
        let before = p.bytes()?;
        Ok(SectorChange { sector: p.sector, after: now.write(was, &before, &limits)?, before })
    });
    // It may stay on the level it was on, so any of them will do. Every byte is checked anyway.
    Ok(Plan::new(changes.collect::<Result<_>>()?, Some((now.levels.to_vec(), now.rate))))
}

/// Put back what a saved copy holds, wherever the mouse differs from it.
pub fn plan_restore(mouse: &Mouse, copy: &Memory) -> Result<Plan> {
    let (_, _, size) = mouse.memory_shape()?;
    let mut changes = Vec::new();
    for p in &copy.profiles {
        let after = p.bytes()?;
        if after.len() != size as usize || !onboard::intact(&after) {
            return Err(Error::Invalid(format!("the saved copy of profile {} is damaged, so it wasn't used", p.sector)));
        }
        changes.push(SectorChange { sector: p.sector, before: mouse.read_sector(p.sector, size)?, after });
    }
    let first = copy.profiles.first().and_then(|p| Some((p.dpi_levels.clone(), p.rate_hz?)));
    Ok(Plan::new(changes, first.filter(|(levels, _)| !levels.is_empty())))
}

/// G HUB writes the mouse's memory too, so the two must never do it at once.
pub fn ghub_running() -> bool {
    if let Some(folder) = crate::fake::folder() {
        return folder.join("ghub-running.txt").exists();
    }
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if list == INVALID_HANDLE_VALUE {
            return true; // can't tell, so don't write
        }
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let mut more = Process32FirstW(list, &mut p) != 0;
        let mut found = false;
        while more && !found {
            let name = String::from_utf16_lossy(&p.szExeFile);
            found = name.trim_end_matches('\0').eq_ignore_ascii_case("lghub_agent.exe");
            more = Process32NextW(list, &mut p) != 0;
        }
        CloseHandle(list);
        found
    }
}

/// Do a plan. Permanent. Keeps a dated copy first, checks every byte after, and puts the old bytes back
/// if anything is wrong. Returns where the copy is.
pub fn store(mouse: &Mouse, plan: &Plan, backups: &Path, stamp: &str, log: &dyn Fn(&str)) -> Result<PathBuf> {
    if ghub_running() {
        return Err(Error::Refused("G HUB is running, and it writes the mouse's memory too. Close it first. Nothing was written".into()));
    }
    let memory = mouse.read_memory()?;
    for c in &plan.changes {
        let now = memory.profiles.iter().find(|p| p.sector == c.sector).map(|p| p.bytes()).transpose()?;
        if now.as_deref() != Some(&c.before) {
            return Err(Error::Invalid("the mouse's memory changed since this was worked out, so nothing was written".into()));
        }
        if c.after.len() != c.before.len() || !onboard::intact(&c.after) {
            return Err(Error::Invalid("Rocker couldn’t verify the new profile. Nothing was written".into()));
        }
    }
    let was = (mouse.mode()?, mouse.dpi()?, mouse.rate()?);
    let copy = keep_copy(&memory, backups, stamp)?;
    log(&format!("ok mouse memory copied to {}", copy.display()));

    if let Err(why) = write_and_check(mouse, plan) {
        log(&format!("FAILED mouse store: {why}; putting the old memory back"));
        let mut broken = Vec::new();
        for c in &plan.changes {
            let back = mouse
                .write_sector(c.sector, &c.before)
                .and_then(|_| mouse.read_sector(c.sector, c.before.len() as u16));
            if back.as_ref() != Ok(&c.before) {
                broken.push(c.sector.to_string());
            }
        }
        // With the program in charge before, the mouse shouldn't end up at the speed in its old memory.
        if let (Mode::Software, dpi, rate) = was {
            let back = mouse.set_mode(Mode::Software).and_then(|_| mouse.set_dpi(dpi)).and_then(|_| mouse.set_rate(rate));
            if let Err(e) = back {
                log(&format!("FAILED to go back to {dpi} DPI and {rate} Hz: {e}"));
            }
        } else if let Err(e) = mouse.set_mode(Mode::Software).and_then(|_| mouse.set_mode(was.0)) {
            log(&format!("FAILED to load the old profile again: {e}"));
        }
        let after = if broken.is_empty() {
            "The old settings are back, checked byte for byte.".to_string()
        } else {
            format!("Couldn’t restore profile {}. The backup is in {}.", broken.join(" and "), copy.display())
        };
        return Err(Error::Refused(format!("Couldn’t save the mouse settings. {}. {after}", why.to_string().trim_end_matches('.'))));
    }
    Ok(copy)
}

fn write_and_check(mouse: &Mouse, plan: &Plan) -> Result<()> {
    for c in &plan.changes {
        mouse.write_sector(c.sector, &c.after)?;
    }
    for c in &plan.changes {
        let got = mouse.read_sector(c.sector, c.after.len() as u16)?;
        if let Some(i) = (0..got.len()).find(|&i| got[i] != c.after[i]) {
            return Err(Error::Refused(format!("byte {i} of profile {} reads back wrong", c.sector)));
        }
    }
    // Going out of its own memory and back in is what makes it read the new profile.
    mouse.set_mode(Mode::Software)?;
    mouse.set_mode(Mode::Onboard)?;
    if let Some((dpi, rate)) = &plan.expect {
        let good = |got: (u16, u16)| dpi.contains(&got.0) && got.1 == *rate;
        let mut got = (mouse.dpi()?, mouse.rate()?);
        for _ in 0..10 {
            if good(got) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100)); // it may need a moment to load the profile
            got = (mouse.dpi()?, mouse.rate()?);
        }
        if !good(got) {
            let wanted = dpi.iter().map(u16::to_string).collect::<Vec<_>>().join(" or ");
            return Err(Error::Refused(format!(
                "from its own memory it runs at {} DPI and {} Hz, not {wanted} and {rate}",
                got.0, got.1
            )));
        }
    }
    Ok(())
}

/// A new file every time; an older copy is never written over. A second one in the same second gets _2,
/// which sorts after the first, so the newest is still last.
fn keep_copy(memory: &Memory, folder: &Path, stamp: &str) -> Result<PathBuf> {
    let failed = |e: std::io::Error| Error::Settings(format!("couldn't keep a copy of the mouse's memory, so nothing was written: {e}"));
    std::fs::create_dir_all(folder).map_err(failed)?;
    let names = std::iter::once(String::new()).chain((2..10).map(|n| format!("_{n}")));
    let mut names = names.map(|more| folder.join(format!("onboard-{stamp}{more}.json")));
    let path = names.find(|p| !p.exists()).ok_or_else(|| failed(std::io::ErrorKind::AlreadyExists.into()))?;
    let text = memory.to_json() + "\n";
    let mut file = std::fs::File::create_new(&path).map_err(failed)?;
    std::io::Write::write_all(&mut file, text.as_bytes()).and_then(|_| file.sync_all()).map_err(failed)?;
    match std::fs::read_to_string(&path) {
        Ok(back) if back == text => Ok(path),
        _ => Err(Error::Settings("the copy of the mouse's memory didn't read back, so nothing was written".into())),
    }
}

/// The newest dated copy, or the first one desk.py made.
pub fn newest_copy(folder: &Path) -> Result<(PathBuf, Memory)> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    names.retain(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("onboard") && n.ends_with(".json")));
    names.sort(); // "onboard-2026..." sorts before "onboard.json", and dates sort in order
    let first = folder.join("onboard.json");
    let path = names.iter().rev().find(|p| **p != first).or(names.last()).cloned();
    let path = path.ok_or_else(|| Error::NotFound(format!("there's no copy of the mouse's memory in {}", folder.display())))?;
    read_copy(&path).map(|m| (path, m))
}

pub fn read_copy(path: &Path) -> Result<Memory> {
    let text = std::fs::read_to_string(path).map_err(|e| Error::Settings(format!("can't read {}: {e}", path.display())))?;
    serde_json::from_str(&text).map_err(|e| Error::Settings(format!("{} has a mistake in it: {e}", path.display())))
}
