//! Adds up the folders inside one folder, when he asks. It's the same walk the scan does, so the sizes are on disk, a
//! file with several names is counted once, and a folder that can't be read is counted.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use super::walk::{Fail, How, Progress, store_apps, walk};
use crate::apps::reg::Pc;

/// The biggest ones are what he's after. The rest are added together.
const MOST: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// Bytes so far.
    Going(u64),
    Done { inside: Vec<(String, u64)>, unread: usize },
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
            if !going.stop.load(Relaxed) {
                tell(Look::Going(going.bytes.load(Relaxed)));
            }
        });
        let done = match done {
            Ok(walked) => {
                let tree = &walked.tree;
                let mut inside: Vec<(String, u64)> = tree.folders_in(0).map(|f| (tree.name(f).to_string(), tree.bytes(f))).collect();
                if tree.loose(0) > 0 {
                    inside.push(("Files in this folder".into(), tree.loose(0)));
                }
                inside.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                if inside.len() > MOST {
                    let rest = inside.split_off(MOST - 1);
                    inside.push((format!("{} smaller ones", rest.len()), rest.iter().map(|(_, b)| b).sum()));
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
        let names: Vec<&str> = inside.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!((names, unread), (vec!["links", "a", "long", "Files in this folder", "empty", "locked"], 1));
        assert_eq!((inside[0].1, inside[2].1, inside[3].1, inside[5].1), (16384 + 131072, 12288, 4096, 0));
        drop(looking);

        let (tell, told) = channel();
        let _gone = look_with(made.root.join("gone").to_str().unwrap(), Vec::new, move |l| tell.send(l).unwrap());
        assert_eq!(told.recv().unwrap(), Look::Failed("That folder isn't there any more.".into()));
        let (tell, told) = channel();
        let _locked = look_with(made.locked.to_str().unwrap(), Vec::new, move |l| tell.send(l).unwrap());
        assert_eq!(told.recv().unwrap(), Look::Failed("Windows won't let this folder be read.".into()));

        // Let go of at once, it says nothing more.
        let (tell, told) = channel();
        drop(look_with(made.root.to_str().unwrap(), Vec::new, move |l| drop(tell.send(l))));
        assert!(told.iter().all(|l| matches!(l, Look::Going(_))));
    }
}
