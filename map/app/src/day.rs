//! Today's local runs. The worker keeps IDs and times only. Display text comes from the checked tree.
use crate::library::db::{Db, Put};
use crate::tree::key;
use chrono::{DateTime, Local};
use std::{collections::{BTreeMap, HashMap}, path::Path, sync::{Arc, OnceLock, mpsc}, time::Instant};

const GAP: i64 = 5 * 60;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span { pub chat: u64, pub from: i64, pub until: Option<i64> }
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Day { pub start: i64, pub spans: Vec<Span> }

fn midnight(now: i64) -> i64 {
    DateTime::from_timestamp(now, 0).unwrap().with_timezone(&Local).date_naive()
        .and_hms_opt(0,0,0).unwrap().and_local_timezone(Local).earliest().map_or(now, |d| d.timestamp())
}

fn grouped(start:i64, runs:impl Iterator<Item=Span>) -> Day {
    let mut runs:Vec<_> = runs.collect();
    runs.sort_unstable_by_key(|s| (s.chat,s.from));
    let mut spans:Vec<Span> = vec![];
    for r in runs {
        if let Some(s) = spans.last_mut() && s.chat == r.chat && s.until.is_none_or(|to| r.from <= to + GAP) {
            s.until = s.until.zip(r.until).map(|(a,b)| a.max(b));
        } else { spans.push(r) }
    }
    Day { start, spans }
}

#[derive(Default)]
struct Reader {
    start: i64, machine: String, last: i64, runs: HashMap<i64,Span>, queued: Vec<i64>,
}
impl Reader {
    fn read(&mut self, dir:&Path, now:i64) -> Result<Day,String> {
        let machine = std::fs::read_to_string(dir.join("environment-id")).map_err(|_| "environment")?;
        let machine = machine.trim();
        if machine.is_empty() { return Err("environment".into()) }
        let db = Db::open(&dir.join("statev2.sqlite"))?;
        db.each("BEGIN", &[], |_| {})?;
        let mut high = 0;
        db.each("SELECT max(rowid) FROM orchestration_v2_projection_runs", &[], |r| high=r.n(0))?;
        let start = midnight(now);
        let fresh = self.start != start || self.machine != machine || high < self.last;
        let after = if fresh { 0 } else { self.last };
        let date = DateTime::from_timestamp(start,0).unwrap().format("%Y-%m-%dT%H:%M:%S").to_string();
        let parse = |s:&str| DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp());
        let mut changed = vec![];
        let mut queued = vec![];
        let mut read = |r:&crate::library::db::Row| {
            if r.s(4) == "queued" { queued.push(r.n(0)); return }
            let from = parse(r.s(2)).unwrap_or(0);
            let end = parse(r.s(3)).or_else(|| (!matches!(r.s(4), "running" | "waiting" | "in_progress" | "starting" | "preparing")).then_some(from));
            if from <= 0 || from > now || end.is_some_and(|v| v < start || v < from) { return }
            changed.push((r.n(0),Span { chat:key(&format!("chat:{machine}:{}",r.s(1))), from:from.max(start), until:end }));
        };
        const SELECT: &str = "SELECT rowid,thread_id,requested_at,completed_at,status FROM orchestration_v2_projection_runs WHERE ";
        // One scan per day. Subsequent reads seek past the cursor and revisit only open rows by integer key.
        let sql = format!("{SELECT}rowid > ? AND (requested_at >= ? OR completed_at >= ? OR (completed_at IS NULL AND status IN ('running','waiting','in_progress','starting','preparing','queued')))");
        db.each(&sql, &[Put::N(after),Put::S(&date),Put::S(&date)], &mut read)?;
        let mut pending = self.runs.iter().filter(|(_,s)| !fresh && s.until.is_none()).map(|(&id,_)|id).collect::<Vec<_>>();
        if !fresh { pending.extend(&self.queued); }
        for batch in pending.chunks(300) {
            let sql = format!("{SELECT}rowid IN ({})", vec!["?";batch.len()].join(","));
            db.each(&sql, &batch.iter().map(|&id|Put::N(id)).collect::<Vec<_>>(), &mut read)?;
        }
        drop(db);
        if fresh { self.runs.clear(); }
        for id in pending { self.runs.remove(&id); }
        self.runs.extend(changed);
        self.queued=queued;
        self.start=start;
        self.last=high;
        self.machine=machine.to_string();
        Ok(grouped(start,self.runs.values().cloned()))
    }
}

// One queued refresh at most. No reader, connection, or timer until the page is requested.
pub fn request() {
    if cfg!(test) || std::env::var_os("PC_MAP_PRACTICE").is_some() || std::env::var_os("PC_MAP_KNOWLEDGE").is_some() { return }
    static ASK: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
    let tx=ASK.get_or_init(|| {
        let (tx,rx) = mpsc::sync_channel(1);
        let _ = std::thread::Builder::new().name("day view".into()).spawn(move || {
            crate::pc::rank(false);
            let Some(home) = std::env::var_os("USERPROFILE") else { return };
            let dir=Path::new(&home).join(".t3/userdata");
            let mut reader=Reader::default();
            let mut previous=None;
            while rx.recv().is_ok() {
                let now=crate::load::now();
                let started=Instant::now();
                let day=reader.read(&dir,now).ok().map(Arc::new);
                let mark=(now/60,day.clone());
                if previous.as_ref()==Some(&mark) { continue }
                if previous.is_none() { crate::save::note(&format!("day view read in {} ms, available {}",started.elapsed().as_millis(),day.is_some())) }
                previous=Some(mark);
                let _=slint::invoke_from_event_loop(move || crate::window::receive_day(day));
            }
        });
        tx
    });
    let _=tx.try_send(());
}

#[derive(Default)]
pub struct Board {
    pub rows: Vec<Entry>, pub lines: Vec<crate::ProjectLine>, pub ticks: Vec<crate::HourMark>,
    pub now: f32, pub height: f32, pub width: f32,
}

#[derive(Clone)]
pub struct Entry {
    pub card:u32, pub key:u64, pub x:f32, pub y:f32, pub width:f32, pub time:String,
}
impl Entry {
    pub fn plain(t:&crate::tree::Tree, card:u32) -> Self {
        Self { card,key:t.nodes[card as usize].key,x:0.,y:0.,width:0.,time:String::new() }
    }
}
pub fn board(app:&crate::app::App, day:&Day, now:i64) -> Option<Board> {
    use crate::tree::{Kind,What,NONE};
    let t=&app.tree;
    let mut lanes=BTreeMap::<u32,Vec<(u32,&Span)>>::new();
    let mut first=now;
    for s in &day.spans {
        let Some(i)=t.find(s.chat) else { continue };
        let n=&t.nodes[i as usize];
        if n.hidden || !matches!(n.what, What::Chat|What::Helper) || t.on_laptop(i) { continue }
        let path=t.path_up(i);
        if path.iter().any(|&p| t.nodes[p as usize].hidden) { continue }
        let project=path.into_iter().find(|&p| t.nodes[p as usize].full==Kind::Project).unwrap_or(NONE);
        lanes.entry(project).or_default().push((i,s));
        first=first.min(s.from);
    }
    if lanes.is_empty() { return None }
    let from = day.start.max(day.start + ((first-day.start)/3600 - 1)*3600);
    let until = (now+1800).max(from+3600);
    let mut b=Board::default();
    b.width=(app.size.0/app.scale-44.).max(560.);
    let left=if b.width>=1000. { 168. } else { 120. };
    let total=b.width-left-6.;
    let x=|when:i64| left+total*((when-from) as f32/(until-from) as f32).clamp(0.,1.);
    b.now=x(now);
    let hours=((until-from) as f32 /3600.).ceil() as i64;
    let step=((hours as f32 * 108./total).ceil() as i64).max(1);
    let clock=|v| DateTime::from_timestamp(v,0).unwrap().with_timezone(&Local).format("%H:%M").to_string();
    for tick in (0..hours).step_by(step as usize) {
        let at=from+tick*3600;
        if at<=now && (b.now-x(at)).abs()>54. { b.ticks.push(crate::HourMark { x:x(at),label:clock(at).into() }); }
    }
    let mut y=36.;
    for (project,mut lane) in lanes {
        let title=if project==NONE { "Other chats" } else { t.nodes[project as usize].title() };
        lane.sort_by_key(|(i,s)|(s.from,*i));
        let mut ends=vec![];
        for (i,s) in lane {
            let end=s.until.unwrap_or(now).min(now);
            let width=(x(end)-x(s.from)).max(132.);
            let at=x(s.from).min(b.width-width-2.);
            let stack=ends.iter().position(|&e| e<=at).unwrap_or(ends.len());
            if stack==ends.len() { ends.push(0.) }
            ends[stack]=at+width+5.;
            let time=match s.until {
                Some(v) if v==s.from => clock(v),
                Some(v) => format!("{} to {}",clock(s.from),clock(v)),
                None => format!("{} to now",clock(s.from)),
            };
            b.rows.push(Entry { card:i,key:key(&format!("{}@{}",s.chat,s.from)),x:at,y:y+7.+stack as f32*64.,width,time });
        }
        let height=ends.len() as f32*64.+10.;
        b.lines.push(crate::ProjectLine { name:title.into(),y,height });
        y+=height;
    }
    if !app.steer.problems.is_empty() {
        let h=app.steer.problems.len() as f32*66.+12.;
        b.lines.push(crate::ProjectLine { name:"Automatic jobs".into(),y,height:h });
        for &i in &app.steer.problems {
            let n=&t.nodes[i as usize];
            b.rows.push(Entry {x:left,y:y+7.,width:total,time:n.when.clone(),..Entry::plain(t,i)});
            y+=66.;
        }
        y+=12.;
    }
    b.height=y;
    Some(b)
}

#[test]
fn times_join_only_nearby_runs_and_refresh_open_ones() {
    let dir = std::env::temp_dir().join(format!("map-synthetic-day-{}",std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path=dir.join("statev2.sqlite");
    std::fs::write(dir.join("environment-id"),"made-up").unwrap();
    let now=crate::load::now();
    let start=midnight(now)-86400;
    let now=start+15*3600;
    let ts=|m:i64| DateTime::from_timestamp(start+3600+m*60,0).unwrap().to_rfc3339();
    Db::make(&path,&format!("CREATE TABLE orchestration_v2_projection_runs(thread_id TEXT,status TEXT,requested_at TEXT,completed_at TEXT,ordinal INTEGER);
        INSERT INTO orchestration_v2_projection_runs VALUES ('a','completed','{}','{}',1),('a','completed','{}','{}',2),('a','running','{}',NULL,3),('b','completed','{}','{}',1)",ts(0),ts(4),ts(9),ts(12),ts(18),ts(4),ts(7)));
    let mut reader=Reader::default();
    let first=reader.read(&dir,now).unwrap();
    assert_eq!(first.spans.len(),3);
    assert!(first.spans.iter().any(|s| s.until.is_none()));
    Db::make(&path,&format!("UPDATE orchestration_v2_projection_runs SET completed_at='{}',status='completed' WHERE rowid=3;
        INSERT INTO orchestration_v2_projection_runs VALUES('a','completed','{}','{}',4)",ts(24),ts(40),ts(56)));
    let next=reader.read(&dir,now).unwrap();
    assert_eq!(next.spans.len(),4);
    assert!(next.spans.iter().all(|s|s.until.is_some()));
    assert_eq!(reader.last,5);
    std::fs::remove_dir_all(dir).unwrap();
}
