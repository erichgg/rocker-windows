//! Adds up the folders inside one folder, when he asks. It's the same walk the scan does, so the sizes are on disk, a
//! file with several names is counted once, and a folder that can't be read is counted.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use super::walk::{Fail, How, Progress, store_apps, walk};
use crate::apps::reg::Pc;

/// The biggest ones are what he's after. The rest are added together.
const MOST: usize = 200;

/// One line of what's in a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub name: String,
    pub bytes: u64,
    /// It's a folder with something in it, so it can be looked inside too. The rest are files, or several things at once.
    pub folder: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// Bytes so far.
    Going(u64),
    Done { inside: Vec<Piece>, unread: usize },
    Later(String),
    Failed(String),
}

/// Dropping this stops the look.
pub struct Looking(Arc<Progress>);

impl Drop for Looking {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

/// `tell` is called on another thread, a few times a second and at the end, and never after this is dropped.
pub fn look(folder: &str, tell: impl FnMut(Look) + Send + 'static) -> Looking {
    // His Store apps are read too, though Windows won't list the folder they're in.
    look_with(folder, || store_apps(&Pc::real().him), tell)
}

/// `known` gives the folders to read though the folder they're in can't be listed. It's asked on the other thread.
fn look_with(folder: &str, known: impl FnOnce() -> Vec<String> + Send + 'static, mut tell: impl FnMut(Look) + Send + 'static) -> Looking {
    let progress = Arc::new(Progress::default());
    let (going, folder) = (progress.clone(), folder.to_string());
    std::thread::spawn(move || {
        // Behind whatever else he's doing. The disk isn't slowed on purpose, because he's waiting for this.
        let how = How { quiet: true, known: known(), ..How::default() };
        let done = walk(&folder, &how, &going, &mut || {
            if !cfg!(test) && !going.stop.load(Relaxed) && let Some(why) = super::keep::something_else_first() {
                going.stop.store(true, Relaxed);
                tell(Look::Later(format!("{why} Try Look inside again later.")));
            }
            if !going.stop.load(Relaxed) {
                tell(Look::Going(going.bytes.load(Relaxed)));
            }
        });
        let done = match done {
            Ok(walked) => {
                let tree = &walked.tree;
                let line = |name: String, bytes: u64| Piece { name, bytes, folder: false };
                let mut inside: Vec<Piece> = tree.folders_in(0).map(|f| Piece { name: tree.name(f).to_string(), bytes: tree.bytes(f), folder: tree.bytes(f) > 0 }).collect();
                if inside.is_empty() {
                    // Only files, so their total says nothing new. The biggest of them do, and the walk has those.
                    inside = walked.big.files.iter().map(|f| line(f.path.rsplit('\\').next().unwrap_or(&f.path).to_string(), f.bytes)).collect();
                    let rest = (tree.files(0) as usize).saturating_sub(inside.len());
                    if rest > 0 {
                        let listed: u64 = inside.iter().map(|f| f.bytes).sum();
                        inside.push(line(smaller(rest), tree.loose(0).saturating_sub(listed)));
                    }
                } else {
                    if tree.loose(0) > 0 {
                        inside.push(line("Files in this folder".into(), tree.loose(0)));
                    }
                    inside.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
                    if inside.len() > MOST {
                        let rest = inside.split_off(MOST - 1);
                        inside.push(line(smaller(rest.len()), rest.iter().map(|p| p.bytes).sum()));
                    }
                }
                Look::Done { inside, unread: tree.unread as usize }
            }
            Err(Fail::NotThere) => Look::Failed("That folder isn't there any more.".into()),
            Err(Fail::Unreadable(_)) => Look::Failed("Windows won't let this folder be read.".into()),
            Err(Fail::Stopped) => return,
        };
        if !going.stop.load(Relaxed) {
            tell(done);
        }
    });
    Looking(progress)
}

fn smaller(n: usize) -> String {
    if n == 1 { "1 smaller one".into() } else { format!("{n} smaller ones") }
}

#[cfg(test)]
mod tests {
    use super::super::walk::tests::made;
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn it_adds_up_and_stops_and_says_when_a_folder_is_gone() {
        let made = made("inside");
        let (tell, told) = channel();
        let looking = look_with(made.root.to_str().unwrap(), Vec::new, move |l| tell.send(l).unwrap());
        let Look::Done { inside, unread } = told.iter().find(|l| !matches!(l, Look::Going(_))).unwrap() else { panic!("it failed") };
        // The biggest first, the files in no folder among them, and the folder nobody may read counted.
        let names: Vec<&str> = inside.iter().map(|p| p.name.as_str()).collect();
        assert_eq!((names.clone(), unread), (vec!["links", "a", "long", "Files in this folder", "empty", "locked"], 1));
        // The long path's folders have lists of their own, which take space. The one at the top can too.
        assert!((12288 + 4096..12288 + 16384).contains(&inside[2].bytes) && (4096..=8192).contains(&inside[3].bytes), "{inside:?}");
        assert_eq!((inside[0].bytes, inside[5].bytes), (16384 + 131072, 0));
        // Only a folder with something in it can be gone into, and the one nobody may read has nothing to show.
        assert_eq!(names.iter().zip(&inside).filter(|(_, p)| p.folder).map(|(name, _)| *name).collect::<Vec<_>>()[..3], ["links", "a", "long"]);
        assert!(!inside[3].folder && !inside[5].folder);
        drop(looking);

        let (tell, told) = channel();
        let _gone = look_with(made.root.join("gone").to_str().unwrap(), Vec::new, move |l| tell.send(l).unwrap());
        assert_eq!(told.recv().unwrap(), Look::Failed("That folder isn't there any more.".into()));
        let (tell, told) = channel();
        let _locked = look_with(made.locked.to_str().unwrap(), Vec::new, move |l| tell.send(l).unwrap());
        assert_eq!(told.recv().unwrap(), Look::Failed("Windows won't let this folder be read.".into()));

        // One with only files in it says which are the biggest, and not only what they come to.
        let only = made.root.join("only");
        std::fs::create_dir_all(&only).unwrap();
        for (name, kb) in [("small", 8), ("biggest", 200), ("middle", 64)] {
            std::fs::write(only.join(name), vec![1; kb * 1024]).unwrap();
        }
        let (tell, told) = channel();
        let _files = look_with(only.to_str().unwrap(), Vec::new, move |l| tell.send(l).unwrap());
        let Look::Done { inside, unread } = told.iter().find(|l| !matches!(l, Look::Going(_))).unwrap() else { panic!("it failed") };
        let file = |name: &str, kb: u64| Piece { name: name.into(), bytes: kb * 1024, folder: false };
        assert_eq!((inside, unread), (vec![file("biggest", 200), file("middle", 64), file("small", 8)], 0));

        // Let go of at once, it says nothing more.
        let (tell, told) = channel();
        drop(look_with(made.root.to_str().unwrap(), Vec::new, move |l| drop(tell.send(l))));
        assert!(told.iter().all(|l| matches!(l, Look::Going(_))));
    }
}
