//! Week geometry. Use a single time scale for all days. Short events need a
//! readable hit target, but only a supplied duration may produce an end time.
use super::*;

struct Block {
    event: RoadEvent,
    start: u32,
    duration: Option<u32>,
    lane: usize,
}

fn place(blocks: &mut [Block], day: NaiveDate, x: f32, width: f32, out: &mut Vec<RoadEvent>) {
    blocks.sort_by_key(|b| (b.start, std::cmp::Reverse(b.duration)));
    let mut first = 0;
    while first < blocks.len() {
        let mut end = first;
        let mut until = 0f32;
        let mut lanes = Vec::<f32>::new();
        // A connected set of overlapping events shares a column grid.
        for b in &mut blocks[first..] {
            if end > first && b.event.y >= until { break }
            let bottom = b.event.y + b.event.h;
            b.lane = lanes.iter().position(|t| *t <= b.event.y).unwrap_or(lanes.len());
            if b.lane == lanes.len() { lanes.push(bottom) } else { lanes[b.lane] = bottom }
            until = until.max(bottom);
            end += 1;
        }
        let cap = (width / 88.).floor().max(1.) as usize;
        let shown = lanes.len().min(cap);
        let more = lanes.len() > shown;
        let spare = if more { 40. } else { 0. };
        let each = (width - spare) / shown as f32;
        let mut hidden = 0;
        for b in &mut blocks[first..end] {
            if b.lane >= shown { hidden += 1; continue }
            b.event.x = x + b.lane as f32 * each;
            b.event.w = each - 2.;
            out.push(b.event.clone());
        }
        if hidden > 0 {
            let mut link = Board::more(hidden, day);
            link.time = format!("+{hidden}").into();
            link.x = x + width - spare;
            link.w = spare;
            link.y = blocks[first].event.y;
            link.h = 24.;
            out.push(link);
        }
        first = end;
    }
}

impl Board {
    pub(super) fn week(&self, h: &Here, found: &[&Plan], m: &RoadSizes, _: &mut Widths, s: &mut Shown) {
        let (start, end) = Board::range(h);
        let count = if h.range == DAY { 1 } else { 7 };
        let today = self.clock.today();
        let now = self.clock.local().time();
        let current = (start..=end).contains(&today);
        let dates = self.on(found, start, end);
        let head = if m.compact { 34. } else { 42. };
        let hours = 60.;
        let wide = (m.main - hours - 10.) / count as f32;
        let mut first = if current { now.hour().min(8) } else { 8 };
        let mut last = if current { now.hour().max(18) } else { 18 };
        let mut late = vec![vec![]; count];
        let mut tasks = vec![vec![]; count];
        let mut timed: Vec<Vec<Block>> = (0..count).map(|_| Vec::new()).collect();
        for (i, column) in timed.iter_mut().enumerate() {
            let d = next(start, i as i64);
            let x = hours + i as f32 * wide;
            s.days.push(RoadCell { code: format!("day/{d}").into(), text: d.format("%a").to_string().into(),
                tip: d.day().to_string().into(), x, y: 0., w: wide, h: head, today: d == today, ..Default::default() });
            if d == today { (s.today_x, s.today_w) = (x, wide) }
            for &(k, time) in dates.get(&d).into_iter().flatten() {
                let p = found[k];
                let mut event = self.event(p, d);
                event.text = p.title.as_str().into();
                event.bar = if p.bad() && p.day == Some(d) { 4 } else if p.meeting { 1 } else if p.personal { 2 } else { 3 };
                if p.missed() && p.day == Some(d) { late[i].push(event); continue }
                let Some(time) = time else { tasks[i].push(event); continue };
                let minute = time.hour() * 60 + time.minute();
                first = first.min(time.hour());
                last = last.max((minute + p.duration.unwrap_or(1).min(1440) - 1).min(1439) / 60);
                let mut stamp = clock_text(time);
                if let Some(n) = p.duration {
                    let end = u64::from(minute) + u64::from(n);
                    stamp.push_str(&format!("–{:02}:{:02}", end / 60 % 24, end % 60));
                    if end >= 1440 { stamp.push_str(&format!(" +{}d", end / 1440)) }
                }
                event.tip = format!("{} · {stamp}", event.tip).into();
                event.time = stamp.into();
                column.push(Block { event, start: minute, duration: p.duration, lane: 0 });
            }
        }
        let mut y = 0.;
        for (is_late, rows) in [(true, late), (false, tasks)] {
            let n = rows.iter().map(Vec::len).max().unwrap_or_default();
            if n == 0 { continue }
            let limit = n.min(3);
            let height = limit as f32 * 27. + 6.;
            s.hours.push(RoadCell { text: if is_late { "Late" } else { "No time" }.into(),
                y, w: hours, h: height, late: is_late, ..Default::default() });
            for (i, mut events) in rows.into_iter().enumerate() {
                if events.len() > limit {
                    let hidden = events.len() - limit + 1;
                    events.truncate(limit - 1);
                    events.push(Board::more(hidden, next(start, i as i64)));
                }
                for (j, mut e) in events.into_iter().enumerate() {
                    e.x = hours + i as f32 * wide + 3.; e.y = y + 3. + j as f32 * 27.;
                    e.w = wide - 6.; e.h = 26.;
                    s.events.push(e);
                }
            }
            y += height;
        }
        let scale = ((m.grid - m.bar - head - y) / (1 + last - first) as f32).max(52.);
        for hour in first..=last {
            let top = y + (hour - first) as f32 * scale;
            s.hours.push(RoadCell { text: format!("{hour:02}:00").into(), y: top, w: hours, h: scale, ..Default::default() });
            if current && now.hour() == hour { s.now_y = top + scale * now.minute() as f32 / 60. }
        }
        s.table = y + (1 + last - first) as f32 * scale;
        for (i, column) in timed.iter_mut().enumerate() {
            for b in column.iter_mut() {
                let e = &mut b.event;
                e.y = y + (b.start - first * 60) as f32 * scale / 60.;
                e.h = (b.duration.unwrap_or(0).min(1440 - b.start) as f32 * scale / 60.).max(25.);
                s.table = s.table.max(e.y + e.h);
            }
            place(column, next(start, i as i64), hours + i as f32 * wide + 3., wide - 5., &mut s.events);
        }
    }
}
