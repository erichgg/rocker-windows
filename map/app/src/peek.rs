//! A closer look at one card without opening anything: the whole picture, the words of a page, or what's known about a chat.

use crate::app::App;
use crate::steer::home;
use crate::tree::{Node, State, What};
use crate::{Main, open, pictures, thumbs};
use slint::ComponentHandle;
use std::cell::Cell;

/// The biggest picture a peek shows, in dots.
const MOST: (u32, u32) = (1900, 1200);

thread_local! {
    static SHOWN: Cell<Option<u64>> = const { Cell::new(None) };
    static REQUEST: Cell<u64> = const { Cell::new(0) };
}

enum Found { Picture(Vec<u8>, u32, u32), Words(String, bool), Nothing(&'static str) }

fn look(n: &Node) -> Found {
    let Some(p) = open::place(n) else { return Found::Nothing("It isn't there any more.") };
    let end = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if pictures::is(&end) {
        return match pictures::large(&p, MOST.0, MOST.1) { Some((px, w, h)) => Found::Picture(px, w, h), None => Found::Nothing("Windows can't read this picture.") };
    }
    match thumbs::words(&p, 60_000) {
        Some(mut t) => {
            if t.len() >= 60_000 || !matches!(end.as_str(),"html"|"htm") && p.metadata().is_ok_and(|m| m.len()>60_000) {
                t.push_str("\n\nPreview limit reached. Open the file to read the rest.");
            }
            Found::Words(t, !matches!(end.as_str(), "md" | "txt" | "html" | "htm" | ""))
        },
        None => match pictures::windows(&p, 1000, 1300) { Some(px) => Found::Picture(px, 1000, 1300), None => Found::Nothing("No preview for this kind of file. Enter opens it.") },
    }
}

/// Whether a peek reads the thing itself, not what's known about it.
fn read(n: &Node) -> bool { matches!(n.what, What::File | What::Page | What::Picture | What::Tool) && n.path.is_some() }

fn facts(a: &App, i: u32) -> String {
    let t = &a.tree;
    let n = &t.nodes[i as usize];
    let mut v = vec![];
    if !n.say.is_empty() { v.push(n.say.clone()) }
    if n.time > 0 { v.push(match n.when.as_str() { "now" => "Active now".into(), w => format!("Last active {w}, at {}", crate::load::clock(n.time)) }) }
    if n.inside > 0 {
        let all = t.branch(i);
        let c = |f: &dyn Fn(&Node) -> bool| all.iter().skip(1).filter(|k| f(&t.nodes[**k as usize])).count();
        let part = |n: usize, one: &str, more: &str| (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { more }));
        let parts: Vec<String> = [part(c(&|n| matches!(n.what, What::Chat | What::Session)), "chat", "chats"), part(c(&|n| matches!(n.what, What::Helper | What::Far)), "helper", "helpers"), part(c(&|n| n.what == What::Picture), "picture", "pictures"), part(c(&|n| matches!(n.what, What::File | What::Page)), "file", "files"), part(c(&|n| n.what == What::Find), "find", "finds")].into_iter().flatten().collect();
        if !parts.is_empty() { v.push(format!("Inside: {}", parts.join(", "))) }
        let named = |s: State| all.iter().map(|k| &t.nodes[*k as usize]).filter(|n| n.state == s && !matches!(n.what, What::Project | What::Area)).map(|n| format!("    {}", n.name)).collect::<Vec<_>>();
        for (s, head) in [(State::Waiting, "Waiting on you:"), (State::Failed, "Failed:"), (State::Missed, "Missed:"), (State::Working, "Working now:")] {
            let l = named(s);
            if !l.is_empty() { v.push(format!("\n{head}\n{}", l.join("\n"))) }
        }
    }
    v.join("\n")
}

pub fn show(ui: &Main, a: &App) {
    let now = a.steer.peek.filter(|k| a.tree.find(*k).is_some());
    if SHOWN.replace(now) == now {
        // Still open while the map goes on: what it says about a chat stays true, and one that became private shuts.
        let Some(i) = now.and_then(|k| a.tree.find(k)) else { return };
        let n = &a.tree.nodes[i as usize];
        if n.hidden && read(n) { ui.set_peek_image(Default::default()); ui.set_peek_pictured(false); ui.set_peek_text("Private. Enter opens it.".into()) }
        else if !read(n) { ui.set_peek_text(facts(a, i).into()) }
        return;
    }
    let request = REQUEST.get().wrapping_add(1);
    REQUEST.set(request);
    ui.set_peeking(now.is_some());
    ui.invoke_focus_map();
    let Some(i) = now.and_then(|k| a.tree.find(k)) else {
        ui.set_peek_image(Default::default());
        ui.set_peek_pictured(false);
        ui.set_peek_name("".into());
        ui.set_peek_home("".into());
        ui.set_peek_text("".into());
        return
    };
    let n = a.tree.nodes[i as usize].clone();
    ui.set_peek_name(n.title().into());
    let mut from = home(&a.tree, i);
    if read(&n) && open::stand_in(&n) { from = format!("The project's own copy. The one this chat changed is gone. {from}") }
    ui.set_peek_home(if n.when.is_empty() { from.into() } else { slint::format!("{from}, {}", n.when) });
    ui.set_peek_open(a.acts(i)[0].label(&n).into());
    ui.set_peek_image(Default::default());
    ui.set_peek_pictured(false);
    ui.set_peek_mono(false);
    ui.set_peek_text("".into());
    ui.invoke_peek_top();
    if !read(&n) { ui.set_peek_text(facts(a, i).into()); return }
    if n.hidden { ui.set_peek_text("Private. Enter opens it.".into()); return }
    let u = ui.as_weak();
    std::thread::Builder::new().name("peek".into()).spawn(move || {
        pictures::begin();
        let f = look(&n);
        let _ = u.upgrade_in_event_loop(move |ui| finish(&ui, request, n.key, f));
    }).expect("a thread");
}

fn finish(ui: &Main, request: u64, key: u64, f: Found) {
    // The same ID may have been hidden and reopened during a slow read.
    if REQUEST.get() != request || SHOWN.get() != Some(key) { return }
    match f {
        Found::Picture(px, w, h) => { ui.set_peek_image(slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&px, w, h))); ui.set_peek_pictured(true) }
        Found::Words(t, mono) => { ui.set_peek_mono(mono); ui.set_peek_text(t.into()) }
        Found::Nothing(s) => ui.set_peek_text(s.into()),
    }
}

#[cfg(test)]
pub fn pending_picture(key: u64) -> impl FnOnce(&Main) {
    let request = REQUEST.get();
    move |ui| finish(ui, request, key, Found::Picture(vec![255; 4], 1, 1))
}
