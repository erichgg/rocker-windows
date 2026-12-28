//! What's beside the list: the start of a text file, a small version of a picture, or what's in a folder. It's read
//! only for the row that's chosen, and forgotten when another one is.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use windows::Win32::UI::Shell::{SIIGBF_INCACHEONLY, SIIGBF_THUMBNAILONLY};

use crate::apps::{Com, Picture, picture};
use crate::names::seconds;

#[derive(Default)]
pub struct Preview {
    pub picture: Option<Picture>,
    pub text: String,
    /// The first few things in a folder, and whether each is a folder.
    pub inside: Vec<(String, bool)>,
    /// How many more there are.
    pub more: usize,
    /// When it last changed.
    pub when: u32,
    pub size: u64,
    pub dir: bool,
    pub gone: bool,
    /// It's only in the cloud, so it's left alone.
    pub away: bool,
    /// Windows won't let us look.
    pub shut: bool,
}

const TEXT: usize = 6 * 1024;
pub const KIDS: usize = 24;
/// Opening one of these would make OneDrive fetch the whole file from the internet.
const NOT_HERE: u32 = 0x0040_0000 | 0x0004_0000 | 0x1000;
const PICTURES: [&str; 22] = [
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "tif", "tiff", "heic", "avif", "jxl", "mp4", "mkv", "mov", "avi",
    "webm", "wmv", "m4v", "jfif", "svg", "psd",
];

/// The word the program is started with to draw one picture apart from everything else, with the file and the size after it.
pub const APART: &str = "--thumbnail";
/// What it writes first, so the picture is found whatever was written before it.
const MARK: &[u8; 8] = b"RKTHUMB1";
/// A kind of file whose own program never answers doesn't hold the preview up for longer than this.
const PATIENCE: Duration = Duration::from_secs(5);
const NO_WINDOW: u32 = 0x0800_0000;
static DRAWN_BY: OnceLock<(PathBuf, Vec<String>)> = OnceLock::new();

/// Another program to draw pictures with, and the words it's started with before the file and the size. Without this
/// it's this program itself, started with `APART`. For a test, whose own program has no such switch.
pub fn draw_with(program: PathBuf, words: Vec<String>) {
    let _ = DRAWN_BY.set((program, words));
}

/// The picture of what's in a file.
///
/// Decision (26 Dec 2026): Windows draws a file's picture with code from whichever program that kind of file belongs
/// to, and for some kinds it runs that code inside whoever asked. The program that asks here holds his clipboard history
/// and hears his keys, so nobody else's code runs in it. It asks only for a picture Windows already has, which runs
/// nobody's code. When there is none, a second copy of the program draws it, hands back the pixels, and ends.
fn thumbnail(path: &Path, size: i32) -> Option<Picture> {
    let had = {
        let _com = Com::new();
        picture(&path.to_string_lossy(), size, size, SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY).ok()
    };
    had.or_else(|| apart(path, size))
}

fn apart(path: &Path, size: i32) -> Option<Picture> {
    let (program, words) = match DRAWN_BY.get() {
        Some(set) => set.clone(),
        None => (std::env::current_exe().ok()?, vec![APART.to_string()]),
    };
    let mut drawing = Command::new(program);
    drawing.args(words).arg(path).arg(size.to_string()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut drawing = drawing.creation_flags(NO_WINDOW).spawn().ok()?;
    let mut out = drawing.stdout.take()?;
    // Read on a thread of its own, so the wait has an end.
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        let _ = done.send(bytes);
    });
    let bytes = wait.recv_timeout(PATIENCE).ok();
    if bytes.is_none() {
        let _ = drawing.kill();
    }
    let _ = drawing.wait();
    read(&bytes?)
}

/// The picture in what the second copy wrote: the mark, how wide and how tall, and four bytes a pixel.
fn read(bytes: &[u8]) -> Option<Picture> {
    let at = bytes.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let number = |from: usize| Some(u32::from_le_bytes(bytes.get(from..from + 4)?.try_into().ok()?));
    let (wide, tall) = (number(at)?, number(at + 4)?);
    if wide == 0 || tall == 0 || wide > 8192 || tall > 8192 {
        return None;
    }
    let pixels = bytes.get(at + 8..at + 8 + wide as usize * tall as usize * 4)?.to_vec();
    Some(Picture { wide, tall, pixels })
}

/// What the second copy does: draw the one picture, write it out, and end. 0 when it wrote one.
pub fn draw_apart(file: &str, size: &str) -> i32 {
    let size = size.parse::<i32>().unwrap_or(0).clamp(16, 1600);
    let _com = Com::new();
    let Ok(p) = picture(file, size, size, SIIGBF_THUMBNAILONLY) else { return 1 };
    let mut out = std::io::stdout().lock();
    let wrote = out.write_all(MARK).and_then(|_| out.write_all(&p.wide.to_le_bytes())).and_then(|_| out.write_all(&p.tall.to_le_bytes()));
    wrote.and_then(|_| out.write_all(&p.pixels)).and_then(|_| out.flush()).is_err() as i32
}

pub fn is_picture(name: &str) -> bool {
    let end = name.rsplit_once('.').map(|(_, e)| e.to_lowercase());
    end.is_some_and(|e| PICTURES.contains(&e.as_str()))
}

pub fn of(path: &Path, wide_px: u32, tall_px: u32) -> Preview {
    let mut p = Preview::default();
    let Ok(about) = fs::metadata(path) else {
        p.gone = !path.exists();
        return p;
    };
    p.when = seconds(about.modified());
    p.size = about.len();
    p.dir = about.is_dir();
    if p.dir {
        folder(path, &mut p);
    } else if about.file_attributes() & NOT_HERE != 0 {
        p.away = true;
    } else {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !is_picture(&name) {
            match start_of(path) {
                Ok(text) => p.text = text.unwrap_or_default(),
                Err(e) => p.shut = e.kind() == std::io::ErrorKind::PermissionDenied,
            }
        }
        // Whatever isn't text may still have a picture, such as the first page of a PDF or a frame of a film.
        if p.text.is_empty() && p.size > 0 && !p.shut {
            p.picture = thumbnail(path, wide_px.max(tall_px).clamp(16, 1600) as i32);
            // Windows can't draw every kind, and an SVG is text underneath.
            if p.picture.is_none() && is_picture(&name) {
                p.text = start_of(path).ok().flatten().unwrap_or_default();
            }
        }
    }
    p
}

fn folder(path: &Path, p: &mut Preview) {
    let all = match fs::read_dir(path) {
        Ok(all) => all,
        Err(e) => return p.shut = e.kind() == std::io::ErrorKind::PermissionDenied,
    };
    let kind = |e: &fs::DirEntry| e.file_type().is_ok_and(|t| t.is_dir());
    let mut all: Vec<(String, bool)> = all.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), kind(&e))).collect();
    all.sort_by_cached_key(|(n, dir)| (!dir, n.to_lowercase()));
    p.more = all.len().saturating_sub(KIDS);
    all.truncate(KIDS);
    p.inside = all;
}

fn start_of(path: &Path) -> std::io::Result<Option<String>> {
    let mut bytes = Vec::with_capacity(TEXT);
    File::open(path)?.take(TEXT as u64).read_to_end(&mut bytes)?;
    Ok(words_in(&bytes))
}

/// The first few lines, if it's text at all.
fn words_in(bytes: &[u8]) -> Option<String> {
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let halves: Vec<u16> = rest.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            String::from_utf16_lossy(&halves)
        }
        b if b.contains(&0) => return None,
        b => {
            let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
            match std::str::from_utf8(b) {
                Ok(t) => t.into(),
                // Cut in the middle of a letter is fine. Anything else is from before UTF-8.
                Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(),
                Err(_) => b.iter().map(|&c| c as char).collect::<String>(),
            }
        }
    };
    if text.starts_with("%PDF") || text.chars().take(400).filter(|c| c.is_control() && !c.is_whitespace()).count() > 4 {
        return None;
    }
    let first = text.trim_start().chars().take(9).collect::<String>().to_lowercase();
    let text = if first.starts_with("<!doctype") || first.starts_with("<html") { words_of(&text) } else { text };
    // Blank lines at the top would waste the little room there is, and a very long line only shows its start.
    let lines = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).take(24);
    let lines = lines.map(|l| l.chars().take(300).collect::<String>().replace('\t', "    "));
    Some(lines.collect::<Vec<_>>().join("\n"))
}

/// The words on a web page, without its code.
fn words_of(page: &str) -> String {
    let mut out = String::new();
    let mut rest = page;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let tag = rest.chars().take(8).collect::<String>().to_lowercase();
        let end = if tag.starts_with("<style") {
            "</style"
        } else if tag.starts_with("<script") {
            "</script"
        } else {
            ""
        };
        if !end.is_empty() {
            match rest.to_ascii_lowercase().find(end) {
                Some(i) => rest = &rest[i..],
                None => return out,
            }
        }
        match rest.find('>') {
            Some(i) => {
                // A bold word in the middle of a line doesn't start a new one.
                let inline = ["b", "/b", "i", "/i", "a", "/a", "em", "/em", "span", "/span", "strong", "/strong", "code", "/code", "kbd", "/kbd"];
                let name = rest[1..i].split_whitespace().next().unwrap_or("").to_lowercase();
                if !inline.contains(&name.as_str()) {
                    out.push('\n');
                }
                rest = &rest[i + 1..];
            }
            None => return out,
        }
    }
    out.push_str(rest);
    let plain = [("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")];
    let words = plain.iter().fold(out, |t, (from, to)| t.replace(from, to));
    let mut lines: Vec<&str> = words.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // The title and the first heading are nearly always the same.
    lines.dedup();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_folders_and_what_isnt_text() {
        let dir = std::env::temp_dir().join(format!("desk-search-preview-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        let of = |name: &str, bytes: &[u8]| {
            fs::write(dir.join(name), bytes).unwrap();
            super::of(&dir.join(name), 100, 100)
        };
        assert_eq!(of("a.txt", b"\n\none\n\ttwo\n").text, "one\n    two");
        assert_eq!(of("b.bin", b"MZ\0\0\x01").text, "");
        assert_eq!(of("c.txt", &[0xFF, 0xFE, b'h', 0, b'i', 0]).text, "hi");
        let page = b"<!doctype html><style>a{}</style><title>Tea &amp; cake</title><h1>Tea &amp; cake</h1><p>One <b>lump</b> or two";
        assert_eq!(of("d.html", page).text, "Tea & cake\nOne lump or two");
        let mut cut = "é".repeat(TEXT).into_bytes();
        cut.insert(0, b'a');
        assert!(of("e.txt", &cut).text.starts_with("aéé"));
        let inside = super::of(&dir, 100, 100);
        assert_eq!(inside.inside[0], ("sub".into(), true));
        assert_eq!((inside.inside.len(), inside.more), (6, 0));
        assert!(super::of(&dir.join("never"), 1, 1).gone);
        fs::remove_dir_all(dir).unwrap();
    }

    /// The whole name of the test below, which is what picks out exactly one test.
    const STAND_IN: &str = "preview::tests::draws_apart";

    /// Not a test. A copy of this file, started by `apart` below, runs this: it's the second copy that draws.
    #[test]
    fn draws_apart() {
        let words: Vec<String> = std::env::args().collect();
        if let [.., file, size] = &words[..] {
            if words.len() == 6 && words[1] == STAND_IN {
                std::process::exit(draw_apart(file, size));
            }
        }
    }

    /// A picture nobody has seen before, so Windows has none of it yet: one colour, with a number of its own in it.
    fn new_picture(dir: &Path, name: &str, colour: [u8; 3]) -> PathBuf {
        let file = dir.join(name);
        let mut made = png::Encoder::new(std::io::BufWriter::new(File::create(&file).unwrap()), 64, 64);
        made.set_color(png::ColorType::Rgb);
        made.set_depth(png::BitDepth::Eight);
        let mut pixels: Vec<u8> = colour.iter().copied().cycle().take(64 * 64 * 3).collect();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos().to_le_bytes();
        pixels[..stamp.len()].copy_from_slice(&stamp);
        made.write_header().unwrap().write_image_data(&pixels).unwrap();
        file
    }

    /// The names of the DLLs in this program right now.
    fn loaded() -> Vec<String> {
        use windows::Win32::System::Diagnostics::ToolHelp::*;
        let mut names = Vec::new();
        // SAFETY: the list is this program's own, the entry is sized as Windows asks, and the handle is closed once.
        unsafe {
            let list = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, std::process::id()).unwrap();
            let mut one = MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
            let mut more = Module32FirstW(list, &mut one).is_ok();
            while more {
                let end = one.szExePath.iter().position(|c| *c == 0).unwrap_or(0);
                names.push(String::from_utf16_lossy(&one.szExePath[..end]).to_lowercase());
                more = Module32NextW(list, &mut one).is_ok();
            }
            let _ = windows::Win32::Foundation::CloseHandle(list);
        }
        names
    }

    #[test]
    fn a_picture_windows_does_not_have_yet_is_drawn_by_a_second_copy_and_not_in_here() {
        draw_with(std::env::current_exe().unwrap(), vec![STAND_IN.into(), "--exact".into(), "--nocapture".into()]);
        let dir = std::env::temp_dir().join(format!("desk-search-apart-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = new_picture(&dir, "coral.png", [255, 94, 95]);
        let before = loaded();
        let p = super::of(&file, 64, 64);
        let picture = p.picture.expect("the second copy drew no picture");
        let middle = (picture.tall / 2 * picture.wide + picture.wide / 2) as usize * 4;
        assert_eq!(&picture.pixels[middle..middle + 3], [255, 94, 95], "the picture isn't the file's");
        // Nothing from outside Windows' own folder came into this program for it.
        let after = loaded();
        let windows = std::env::var("SystemRoot").unwrap().to_lowercase();
        let came: Vec<&String> = after.iter().filter(|dll| !before.contains(dll) && !dll.starts_with(&windows)).collect();
        assert!(came.is_empty(), "drawing the picture brought these into this program: {came:?}");
        // The control: drawn in here, the way it was before, the same kind of picture does bring its drawing code in.
        // If it didn't, the lines above would prove nothing.
        let other = new_picture(&dir, "teal.png", [0, 128, 128]);
        let drawn = {
            let _com = Com::new();
            super::picture(&other.to_string_lossy(), 64, 64, SIIGBF_THUMBNAILONLY).is_ok()
        };
        let here: Vec<String> = loaded().into_iter().filter(|dll| !after.contains(dll)).collect();
        assert!(drawn && !here.is_empty(), "drawing in here brought nothing in ({drawn}), so this test proves nothing");
        println!("drawn apart, nothing of the drawing came in here. Drawn in here, these did: {here:?}");
        // What the copy wrote is checked before it's believed.
        assert!(read(b"nothing").is_none() && read(b"RKTHUMB1\x02\0\0\0\x02\0\0\0short").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    /// What each way costs, and what each brings into this program. Run with --ignored --nocapture.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn what_each_way_of_drawing_costs() {
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows::Win32::System::Threading::GetCurrentProcess;
        draw_with(std::env::current_exe().unwrap(), vec![STAND_IN.into(), "--exact".into(), "--nocapture".into()]);
        let dir = std::env::temp_dir().join(format!("desk-search-cost-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let memory = || {
            let mut m = PROCESS_MEMORY_COUNTERS::default();
            // SAFETY: the structure is this size, and it's this program asking about itself.
            unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size_of::<PROCESS_MEMORY_COUNTERS>() as u32).unwrap() };
            (m.WorkingSetSize as f64 / 1048576.0, m.PagefileUsage as f64 / 1048576.0)
        };
        let timed = |what: &dyn Fn() -> bool| {
            let start = std::time::Instant::now();
            let got = what();
            (start.elapsed().as_secs_f64() * 1000.0, got)
        };
        let _com = Com::new();
        let name = |file: &Path| file.to_string_lossy().into_owned();
        // Something of the shell's first, so neither way pays for waking it.
        let _ = picture(&name(&std::env::current_exe().unwrap()), 32, 32, windows::Win32::UI::Shell::SIIGBF_ICONONLY);
        let (start, at_start) = (loaded(), memory());
        println!("at the start: {} DLLs, {:.1} MB in use, {:.1} MB its own", start.len(), at_start.0, at_start.1);

        let mut misses = Vec::new();
        let mut aparts = Vec::new();
        for n in 0..8 {
            let file = new_picture(&dir, &format!("new-{n}.png"), [10 * n as u8, 94, 95]);
            misses.push(timed(&|| picture(&name(&file), 256, 256, SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY).is_ok()));
            aparts.push(timed(&|| apart(&file, 256).is_some()));
        }
        let (after_new, new_memory) = (loaded(), memory());
        println!("asking for one Windows doesn't have: {:?}", misses.iter().map(|m| format!("{:.2} ms {}", m.0, if m.1 { "had" } else { "none" })).collect::<Vec<_>>());
        println!("a second copy drawing it: {:?}", aparts.iter().map(|m| format!("{:.0} ms {}", m.0, if m.1 { "drawn" } else { "nothing" })).collect::<Vec<_>>());
        let came: Vec<&String> = after_new.iter().filter(|dll| !start.contains(dll)).collect();
        println!("after the new way: {} more DLLs in here {came:?}, {:+.1} MB in use, {:+.1} MB its own", came.len(), new_memory.0 - at_start.0, new_memory.1 - at_start.1);
        let again: Vec<_> = (0..8).map(|n| timed(&|| picture(&name(&dir.join(format!("new-{n}.png"))), 256, 256, SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY).is_ok())).collect();
        println!("asking again for the same eight: {:?}", again.iter().map(|m| format!("{:.2} ms {}", m.0, if m.1 { "had" } else { "none" })).collect::<Vec<_>>());

        let mut olds = Vec::new();
        for n in 0..8 {
            let file = new_picture(&dir, &format!("old-{n}.png"), [94, 10 * n as u8, 95]);
            olds.push(timed(&|| picture(&name(&file), 256, 256, SIIGBF_THUMBNAILONLY).is_ok()));
        }
        let (after_old, old_memory) = (loaded(), memory());
        println!("the old way, drawn in here: {:?}", olds.iter().map(|m| format!("{:.0} ms {}", m.0, if m.1 { "drawn" } else { "nothing" })).collect::<Vec<_>>());
        let came: Vec<&String> = after_old.iter().filter(|dll| !after_new.contains(dll)).collect();
        println!("after the old way: {} more DLLs in here {came:?}, {:+.1} MB in use, {:+.1} MB its own", came.len(), old_memory.0 - new_memory.0, old_memory.1 - new_memory.1);
        fs::remove_dir_all(dir).unwrap();
    }
}
