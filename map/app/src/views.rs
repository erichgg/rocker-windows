//! The activity list uses the cards' checked words. Only keys survive a refresh or a restart.
use crate::app::App;
use crate::day::{Board, Entry};
use crate::tree::{Node, State, What};
use crate::{Activity, Main};
use slint::{Model, ModelRc, VecModel};

fn section(n: &Node) -> Option<i32> {
    match (n.what, n.state) {
        (_, State::Waiting) => Some(0),
        (w, State::Working) if w.works() => Some(1),
        (What::Job, State::Failed) => Some(2),
        (What::Job, State::Missed) => Some(3),
        _ => None,
    }
}

impl App {
    pub fn happening(&mut self, open: bool) {
        if self.steer.happening == open { return }
        self.leave();
        self.steer.happening = open;
        self.steer.peek = None;
        self.steer.menu = None;
        self.steer.finding = false;
        if open {
            if !self.steer.laptop { crate::day::request() }
            self.steer.current = self.activities().rows.first().map(|row| row.key)
        }
    }

    fn activities(&self) -> Board {
        if self.steer.laptop { return Board::default() }
        let live = self.saved.is_none() && self.trust.live && crate::window::stale_at().is_none();
        let mut board = self.steer.day.as_ref().and_then(|d| crate::day::board(self,d,crate::load::now())).unwrap_or_default();
        let entry = |&i:&u32| Entry::plain(&self.tree,i);
        let mut rows = vec![];
        if live { rows.extend(self.waiting.iter().map(entry)); }
        if board.lines.is_empty() {
            rows.extend(self.at_work.iter().filter(|&&i| live || self.tree.nodes[i as usize].what == What::Job && self.saved.is_none()).map(entry));
            rows.extend(self.steer.problems.iter().map(entry));
        } else {
            rows.append(&mut board.rows);
        }
        board.rows=rows;
        board
    }

    fn current(&self, rows: &[Entry]) -> usize {
        self.steer.current.and_then(|k| rows.iter().position(|r| r.key == k)).unwrap_or_default()
    }

    pub fn step_activity(&mut self, by: isize) {
        let rows = self.activities().rows;
        if rows.is_empty() { return }
        let pos = self.current(&rows).saturating_add_signed(by).min(rows.len()-1);
        self.steer.current = Some(rows[pos].key);
    }

    pub fn visit_activity(&mut self, key: Option<u64>) {
        let rows = self.activities().rows;
        let i = match key {
            Some(k) => self.tree.find(k).filter(|i| rows.iter().any(|r| r.card == *i)),
            None => rows.get(self.current(&rows)).map(|r| r.card),
        };
        if let Some(i) = i { self.go_to(i) }
    }

    fn activity(&self, entry: Entry) -> Activity {
        let i=entry.card;
        let n = &self.tree.nodes[i as usize];
        let block = entry.width > 0. && n.what != What::Job;
        let group = if block { 4 } else { section(n).unwrap_or(2) };
        let name = if n.hidden { if n.what == What::Job { "Private job" } else { "Private chat" } } else { n.name.as_str() };
        let home = if n.hidden { String::new() } else { self.home(i) };
        let detail = if n.hidden { "Details hidden".to_owned() }
            else if block { entry.time.clone() }
            else if group >= 2 && !n.when.is_empty() { format!("{} · {}", n.say, n.when) }
            else if group == 1 && n.say == "Working" { n.when.clone() }
            else { n.say.clone() };
        let status = ["Waiting for you", "Working", "Failed", "Missed", "Today"][group as usize];
        let palette = crate::look::Hue::themed(if n.hidden { 0. } else { n.hue }, self.light);
        let colour = |ink: crate::look::Ink| {
            let [r,g,b,_] = ink.0.to_le_bytes();
            slint::Color::from_rgb_u8(r,g,b)
        };
        Activity { x_pos: entry.x, y_pos: entry.y, span: entry.width, n: i as i32, tint: colour(palette.card), ink: colour(palette.ink), name: name.into(), home: home.into(), detail: detail.into(), status: status.into(), group }
    }

    pub fn show_activity(&self, ui: &Main) {
        ui.set_happening(self.steer.happening);
        ui.set_schedule_note(if self.steer.laptop { "".into() } else {
            match self.trust.schedule {
                None => "Reading scheduled jobs".into(),
                Some(false) => "Couldn’t read scheduled jobs".into(),
                Some(true) => "".into(),
            }
        });
        if !self.steer.happening {
            if ui.get_activities().row_count() != 0 { ui.set_activities(Default::default()) }
            return
        }
        let board = self.activities();
        ui.set_chart_height(board.height);
        ui.set_chart_now(board.now);
        ui.set_chart_width(board.width);
        ui.set_projects(ModelRc::new(VecModel::from(board.lines)));
        ui.set_hours(ModelRc::new(VecModel::from(board.ticks)));
        ui.set_activities(ModelRc::new(VecModel::from(board.rows.iter().map(|e| self.activity(e.clone())).collect::<Vec<_>>())));
        ui.set_current(self.current(&board.rows) as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Tree, NONE, Kind};

    #[test]
    fn an_answer_is_different_from_a_chat_that_carried_on() {
        let mut t = Tree::default();
        t.add(NONE, "one", What::Chat, Kind::Chat, "One".into(), 30.);
        let n = &mut t.nodes[0];
        for (state, group) in [(State::Waiting, Some(0)), (State::Working, Some(1)), (State::Asked, None), (State::Failed, None)] {
            n.state = state;
            assert_eq!(section(n), group)
        }
        n.what = What::Job;
        assert_eq!(section(n), Some(2))
    }
}
