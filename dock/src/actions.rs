use crate::model::{App, CellId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Rocker,
    Quick,
    Notifications,
    Page(usize, &'static str),
    SystemSettings(&'static str),
    UseWindows,
    Always,
    Launch(String),
    Pin(String),
    CloseAll(String),
    Focus(String, isize, bool),
    Close(String, isize),
    Pick(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    Act(Action),
    AppMenu(String),
    DockMenu,
    RockerMenu,
    QuickMenu,
    ClockMenu,
    TrayMenu,
    Windows(String),
    Overflow,
}

pub fn pressed(cell: CellId, press: Press, apps: &[App]) -> Option<Open> {
    use Action::*;
    let act = |what| Some(Open::Act(what));
    match (cell, press) {
        (CellId::App(i), press) => {
            let app = apps.get(i)?;
            let key = app.key.clone();
            match (press, app.windows.as_slice()) {
                (Press::Right, _) => Some(Open::AppMenu(key)),
                (Press::Middle, _) | (Press::Left, []) => act(Launch(key)),
                (Press::Left, [window]) => act(Focus(key, window.id, true)),
                (Press::Left, _) => Some(Open::Windows(key)),
            }
        }
        (CellId::Start, Press::Right) => Some(Open::DockMenu),
        (CellId::Rocker, Press::Right) => Some(Open::RockerMenu),
        (CellId::Quick, Press::Right) => Some(Open::QuickMenu),
        (CellId::Clock, Press::Right) => Some(Open::ClockMenu),
        (CellId::Start, Press::Left) => act(Start),
        (CellId::Rocker, Press::Left) => act(Rocker),
        (CellId::More, Press::Left) => Some(Open::Overflow),
        (CellId::Arrow, Press::Left) => Some(Open::TrayMenu),
        (CellId::Quick, Press::Left) => act(Quick),
        (CellId::Bell | CellId::Clock, Press::Left) => act(Notifications),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Face, Win};

    #[test]
    fn one_button_uses_the_number_of_windows_and_middle_always_launches() {
        let app = |count| App {
            key: "notes".into(), name: "Notes".into(), face: Face::Blank, pinned: true,
            windows: (1..=count).map(|id| Win { id, title: format!("Note {id}") }).collect(),
            front: false, wants: false,
        };
        let cell = CellId::App(0);
        assert_eq!(pressed(cell, Press::Left, &[app(0)]), Some(Open::Act(Action::Launch("notes".into()))));
        assert_eq!(pressed(cell, Press::Left, &[app(1)]), Some(Open::Act(Action::Focus("notes".into(), 1, true))));
        assert_eq!(pressed(cell, Press::Left, &[app(2)]), Some(Open::Windows("notes".into())));
        assert_eq!(pressed(cell, Press::Right, &[app(2)]), Some(Open::AppMenu("notes".into())));
        assert_eq!(pressed(cell, Press::Middle, &[app(2)]), Some(Open::Act(Action::Launch("notes".into()))));
        assert_eq!(pressed(cell, Press::Left, &[]), None);
    }
}
