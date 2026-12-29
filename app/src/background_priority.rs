//! The controls in Apps → Background priority. File changes happen only on a user action.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ComponentHandle, SharedString, Weak};

use crate::priority_rules::{self, Rule, Rules};
use crate::tools::steady::fill;
use crate::{Apps, DeskWindow, PriorityRow, model};

struct Page {
    ui: Weak<DeskWindow>,
    home: PathBuf,
    system: String,
    selected: RefCell<Option<String>>,
}

pub fn connect(ui: &DeskWindow, home: &Path) {
    #[cfg(not(feature = "released"))]
    if let Some(folder) = desk_control::fake::folder() {
        if let Some(system) = folder.join("batch-tools").to_str() {
            connect_at(ui, home, system.to_owned());
        }
        return;
    }
    let Some(system) = priority_rules::system_dir() else { return };
    connect_at(ui, home, system);
}

fn connect_at(ui: &DeskWindow, home: &Path, system: String) {
    let page = Rc::new(Page { ui: ui.as_weak(), home: home.to_owned(), system, selected: RefCell::new(None) });
    let apps = ui.global::<Apps>();
    apps.set_has_priority(true);
    apps.set_priority_example(format!("{}\\sort.exe", page.system).into());
    apps.set_priority_backup(format!("{}\\robocopy.exe", page.system).into());
    macro_rules! wire {
        ($on:ident, |$p:ident, $a:ident $(, $arg:ident)*| $body:expr) => {{
            let $p = page.clone();
            apps.$on(move |$($arg),*| {
                if let Some(ui) = $p.ui.upgrade() {
                    let $a = ui.global::<Apps>();
                    $body;
                }
            });
        }};
    }
    wire!(on_priority_open, |p, a| {
        a.set_priority_edit(0);
        p.refresh(&a);
    });
    wire!(on_priority_refresh, |p, a| {
        p.refresh(&a);
    });
    wire!(on_priority_select, |p, a, index| {
        let path = slint::Model::row_data(&a.get_priority_rows(), index.max(0) as usize).map(|row| row.path.to_string());
        *p.selected.borrow_mut() = path;
        a.set_priority_edit(0);
        p.refresh(&a);
    });
    wire!(on_priority_edit_picked, |p, a, edit| {
        a.set_priority_path(if edit == 2 { a.get_priority_one().path } else { SharedString::default() });
        a.set_priority_edit(edit);
        p.say(&a, "", false);
    });
    wire!(on_priority_save, |p, a, path| {
        let edit = a.get_priority_edit();
        let result = p.change(|rules, selected| {
            let entered = path.trim();
            if !priority_rules::supported(entered, &p.system) {
                return Err("Choose Windows Robocopy, Sort, Find, or Findstr from the Windows system folder.".into());
            }
            let full = priority_rules::program(entered)?;
            if !priority_rules::supported(&full, &p.system) {
                return Err("Choose Windows Robocopy, Sort, Find, or Findstr from the Windows system folder.".into());
            }
            if rules.programs.iter().any(|r| r.matches(&full) && !(edit == 2 && selected == Some(r.path.as_str()))) {
                return Err("There’s already a rule for this file.".into());
            }
            let rule = Rule { path: full.clone(), enabled: false };
            match edit {
                1 => rules.programs.push(rule),
                2 => *chosen(rules, selected)? = rule,
                _ => return Err("Open Add program or Change file first.".into()),
            }
            Ok(Some(full))
        });
        // Change file comes where Save was, so a second tap would open the form again.
        if let (Ok(_), Some(ui)) = (&result, p.ui.upgrade()) { crate::decided(&ui); }
        p.changed(&a, result);
    });
    wire!(on_priority_toggle, |p, a| {
        let result = p.change(|rules, selected| {
            let rule = chosen(rules, selected)?;
            if !rule.enabled {
                let current = priority_rules::program(&rule.path)?;
                if !rule.matches(&current) || !priority_rules::supported(&current, &p.system) {
                    return Err("Rocker couldn’t verify this Windows batch utility.".into());
                }
            }
            rule.enabled = !rule.enabled;
            Ok(Some(rule.path.clone()))
        });
        p.changed(&a, result);
    });
    wire!(on_priority_remove, |p, a| {
        if let Some(ui) = p.ui.upgrade() { crate::decided(&ui); }
        let result = p.change(|rules, selected| {
            let removing = chosen(rules, selected)?.path.clone();
            rules.programs.retain(|r| !r.matches(&removing));
            Ok(None)
        });
        p.changed(&a, result);
    });
}

fn chosen<'a>(rules: &'a mut Rules, selected: Option<&str>) -> Result<&'a mut Rule, String> {
    rules.programs.iter_mut().find(|r| selected.is_some_and(|s| r.matches(s)))
        .ok_or_else(|| "Choose a saved rule first.".into())
}

impl Page {
    fn change(&self, edit: impl FnOnce(&mut Rules, Option<&str>) -> Result<Option<String>, String>) -> Result<Rules, String> {
        let _only = desk_control::session::Lock::take_for("priority-rules", 250).map_err(|e| e.to_string())?;
        let mut rules = Rules::load(&self.home)?;
        let selected = edit(&mut rules, self.selected.borrow().as_deref())?;
        rules.programs.sort_by_cached_key(|r| r.name().to_ascii_lowercase());
        rules.save(&self.home)?;
        #[cfg(not(test))]
        crate::tray::ask("priority");
        *self.selected.borrow_mut() = selected;
        Ok(rules)
    }

    fn say(&self, apps: &Apps, text: &str, bad: bool) {
        apps.set_priority_note(text.into());
        apps.set_priority_bad(bad);
    }

    fn refresh(&self, apps: &Apps) {
        match Rules::load(&self.home) {
            Ok(rules) => {
                // A draft for a removed rule must never be saved over the next row.
                if apps.get_priority_edit() == 2 && !rules.programs.iter().any(|r| r.matches(apps.get_priority_one().path.as_str())) {
                    apps.set_priority_edit(0);
                }
                self.show(apps, &rules);
                self.say(apps, "", false);
            }
            Err(e) => {
                apps.set_priority_unavailable(true);
                apps.set_priority_chosen(-1);
                apps.set_priority_one(PriorityRow::default());
                apps.set_priority_rows(model(Vec::new()));
                apps.set_priority_edit(0);
                self.say(apps, &e, true);
            }
        }
    }

    fn changed(&self, apps: &Apps, result: Result<Rules, String>) {
        match result {
            Ok(rules) => {
                apps.set_priority_edit(0);
                self.show(apps, &rules);
                self.say(apps, "", false);
            }
            Err(e) => {
                self.refresh(apps);
                if !apps.get_priority_unavailable() {
                    self.say(apps, &e, true);
                }
            }
        }
    }

    fn show(&self, apps: &Apps, rules: &Rules) {
        apps.set_priority_unavailable(false);
        let rows: Vec<_> = rules.programs.iter().map(|r| PriorityRow {
            name: r.name().into(),
            path: r.path.as_str().into(),
            enabled: r.enabled,
        }).collect();
        let mut selected = self.selected.borrow_mut();
        let index = rows.iter().position(|row| selected.as_deref() == Some(row.path.as_str()))
            .or_else(|| (!rows.is_empty()).then_some(0));
        apps.set_priority_chosen(index.map_or(-1, |i| i as i32));
        apps.set_priority_one(index.map(|i| rows[i].clone()).unwrap_or_default());
        *selected = index.map(|i| rows[i].path.to_string());
        fill(apps.get_priority_rows(), rows, |m| apps.set_priority_rows(m));
    }
}

#[cfg(test)]
static PRIORITY_PAGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
#[test]
fn priority_saves_respect_the_trays_lock() {
    use desk_control::session::Lock;
    use std::sync::mpsc::channel;
    use std::time::Duration;
    let _alone = PRIORITY_PAGE.lock().unwrap();
    let home = crate::stand_ins().join("priority-lock");
    std::fs::create_dir_all(&home).unwrap();
    let file = home.join("background-priority.json");
    let (ready, started) = channel();
    let (release, wait) = channel();
    let tray = std::thread::spawn(move || {
        let _guard = Lock::take("priority-rules").unwrap();
        ready.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let page = Page { ui: Weak::default(), home: home.clone(), system: String::new(), selected: RefCell::default() };
    let attempt = page.change(|_, _| Ok(None));
    release.send(()).unwrap();
    tray.join().unwrap();
    let refused = attempt.err().is_some_and(|e| e.contains("priority-rules")) && !file.exists();
    page.change(|_, _| Ok(None)).unwrap();
    assert!(file.is_file());
    std::fs::remove_dir_all(home).unwrap();
    assert!(refused, "the page wrote while the tray owned the rules");
}

#[cfg(all(test, feature = "try"))]
mod tests {
    use super::*;

    #[test]
    fn priority_acceptance_saves_disables_and_removes_a_fixture_rule() {
        let _alone = PRIORITY_PAGE.lock().unwrap();
        crate::stand_ins();
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let folder = std::env::temp_dir().join(format!("solaccept-priority-ui-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let exe = folder.join("robocopy.exe");
        std::fs::write(&exe, "fixture path only; never launched").unwrap();
        connect_at(&ui, &folder, folder.to_str().unwrap().to_owned());
        let apps = ui.global::<Apps>();
        apps.invoke_priority_open();
        apps.invoke_priority_edit_picked(1);
        let unsupported = folder.join("server.exe").to_string_lossy().into_owned();
        apps.invoke_priority_save(unsupported.into());
        assert!(apps.get_priority_bad());
        apps.invoke_priority_save(exe.to_string_lossy().as_ref().into());
        assert_eq!(apps.get_priority_one().name, "robocopy.exe");
        assert!(!apps.get_priority_one().enabled);
        apps.invoke_priority_toggle();
        assert!(apps.get_priority_one().enabled);
        apps.invoke_priority_open();
        assert!(apps.get_priority_one().enabled);
        let file = folder.join("background-priority.json");
        let saved = std::fs::read(&file).unwrap();
        std::fs::write(&file, "{corrupt").unwrap();
        apps.invoke_priority_refresh();
        assert!(apps.get_priority_unavailable() && apps.get_priority_bad());
        assert_eq!(apps.get_priority_chosen(), -1);
        assert!(apps.get_priority_one().path.is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{corrupt");
        std::fs::write(&file, saved).unwrap();
        apps.invoke_priority_open();
        assert!(!apps.get_priority_unavailable() && !apps.get_priority_bad());
        assert!(apps.get_priority_one().enabled);
        apps.invoke_priority_toggle();
        assert!(!apps.get_priority_one().enabled);
        apps.invoke_priority_remove();
        assert_eq!(apps.get_priority_chosen(), -1);
        assert!(Rules::load(&folder).unwrap().programs.is_empty());
        std::fs::remove_file(exe).unwrap();
        std::fs::remove_file(folder.join("background-priority.json")).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
}
