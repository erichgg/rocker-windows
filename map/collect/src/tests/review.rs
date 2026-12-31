//! An invented T3 server, chats, and sign-in. Each test holds one fault an outside review found on 28 December 2026.
use super::*;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64}};
use std::time::Instant;

fn sha1(d: &[u8]) -> [u8; 20] {
    let mut h = [0x67452301u32, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut m = d.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 { m.push(0) }
    m.extend(((d.len() as u64) * 8).to_be_bytes());
    for c in m.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 { w[i] = u32::from_be_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()) }
        for i in 16..80 { w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1) }
        let [mut a, mut b, mut cc, mut dd, mut e] = h;
        for (i, x) in w.iter().enumerate() {
            let (f, k) = match i { 0..20 => ((b & cc) | (!b & dd), 0x5A827999), 20..40 => (b ^ cc ^ dd, 0x6ED9EBA1),
                40..60 => ((b & cc) | (b & dd) | (cc & dd), 0x8F1BBCDC), _ => (b ^ cc ^ dd, 0xCA62C1D6u32) };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*x);
            e = dd; dd = cc; cc = b.rotate_left(30); b = a; a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, cc, dd, e]) { *x = x.wrapping_add(y) }
    }
    let mut o = [0; 20];
    for (i, x) in h.iter().enumerate() { o[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes()) }
    o
}
fn b64(d: &[u8]) -> String {
    let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    d.chunks(3).map(|c| {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        (0..4).map(|i| if i > c.len() { '=' } else { t[(n >> (18 - 6 * i) & 63) as usize] as char }).collect::<String>()
    }).collect()
}
#[derive(Default)]
struct Inner {
    rows: Mutex<Value>,
    out: Mutex<Vec<Value>>,       // chunks still to send
    asked: Mutex<Vec<String>>,    // everything the reader sent
    subs: AtomicU64,
    pings: Mutex<Vec<Instant>>,
    drop: AtomicBool,             // close every connection
    frozen: AtomicBool,           // stay open, answer nothing
}
#[derive(Clone)]
struct Fake(Arc<Inner>);
fn frame(s: &mut TcpStream, v: &Value) -> io::Result<()> {
    let b = serde_json::to_vec(v).unwrap();
    let mut h = vec![0x81u8];
    if b.len() < 126 { h.push(b.len() as u8) } else if b.len() < 65536 { h.push(126); h.extend((b.len() as u16).to_be_bytes()) }
    else { h.push(127); h.extend((b.len() as u64).to_be_bytes()) }
    h.extend(b);
    s.write_all(&h)
}
impl Fake {
    fn start(f: &Fixture, rows: Value) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let me = Fake(Arc::new(Inner::default()));
        *me.0.rows.lock().unwrap() = rows;
        f.put(".t3/userdata/server-runtime.json", &json!({"pid":1,"port":port,"serverVersion":"0.1.18"}).to_string());
        let s = me.clone();
        std::thread::spawn(move || for c in l.incoming().flatten() { let s = s.clone(); std::thread::spawn(move || { let _ = s.serve(c); }); });
        me
    }
    fn serve(&self, mut c: TcpStream) -> io::Result<()> {
        loop {
            let mut h = Vec::new();
            let mut b = [0u8; 1];
            while !h.ends_with(b"\r\n\r\n") { if c.read(&mut b)? == 0 { return Ok(()) } h.push(b[0]) }
            let text = String::from_utf8_lossy(&h).into_owned();
            let first = text.lines().next().unwrap().to_owned();
            self.0.asked.lock().unwrap().push(first.clone());
            while self.0.frozen.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(20)) }
            if first.contains("/api/") {
                let body = json!({"schemaVersion":2,"snapshotSequence":1,"eventLogId":"e","threads":*self.0.rows.lock().unwrap()}).to_string();
                write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
                continue;
            }
            let key = text.lines().find_map(|l| l.to_ascii_lowercase().starts_with("sec-websocket-key:").then(|| l[18..].trim().to_owned())).unwrap();
            let acc = b64(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
            write!(c, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {acc}\r\n\r\n")?;
            self.0.subs.fetch_add(1, Ordering::SeqCst);
            let mut r = c.try_clone()?;
            let mut back = c.try_clone()?;
            let log = self.clone();
            let pongs = Arc::new(AtomicU64::new(0));
            let asked = pongs.clone();
            std::thread::spawn(move || -> io::Result<()> {
                loop {
                    let mut h = [0u8; 2];
                    r.read_exact(&mut h)?;
                    let mut n = (h[1] & 127) as usize;
                    if n == 126 { let mut x = [0; 2]; r.read_exact(&mut x)?; n = u16::from_be_bytes(x) as usize }
                    let mut k = [0; 4];
                    r.read_exact(&mut k)?;
                    let mut d = vec![0; n];
                    r.read_exact(&mut d)?;
                    for (i, x) in d.iter_mut().enumerate() { *x ^= k[i % 4] }
                    if h[0] & 15 == 8 { if !log.0.frozen.load(Ordering::SeqCst) { back.write_all(&[0x88, 2, 3, 0xE8])?; } return Ok(()) }
                    if h[0] & 15 == 1 {
                        let text = String::from_utf8_lossy(&d).into_owned();
                        if text.contains("Ping") {
                            log.0.pings.lock().unwrap().push(Instant::now());
                            if !log.0.frozen.load(Ordering::SeqCst) { asked.fetch_add(1, Ordering::SeqCst); }
                        }
                        else { log.0.asked.lock().unwrap().push(text) }
                    }
                }
            });
            std::thread::sleep(Duration::from_millis(50));
            frame(&mut c, &json!({"_tag":"Chunk","requestId":"1","values":[{"kind":"synchronized"}]}))?;
            loop {
                if self.0.drop.load(Ordering::SeqCst) { c.shutdown(std::net::Shutdown::Both)?; return Ok(()) }
                if pongs.swap(0, Ordering::SeqCst) > 0 { frame(&mut c, &json!({"_tag":"Pong"}))? }
                let next = { let mut q = self.0.out.lock().unwrap(); (!q.is_empty()).then(|| q.remove(0)) };
                match next { Some(v) => frame(&mut c, &v)?, None => std::thread::sleep(Duration::from_millis(5)) }
            }
        }
    }
    fn send(&self, events: Value) { self.0.out.lock().unwrap().push(json!({"_tag":"Chunk","requestId":"1","values":events})) }
    fn patch(&self, id: &str, p: Value) { self.send(json!([{"kind":"thread.patched","sequence":2,"location":"active","threadId":id,"patch":p}])) }
    fn cut(&self) { self.0.drop.store(true, Ordering::SeqCst); }
    fn heal(&self) { self.0.drop.store(false, Ordering::SeqCst); }
}
fn row(id: &str) -> Value { json!({"id":id,"status":"idle","updatedAt":"2027-01-01T00:01:00Z","pendingRuntimeRequest":null}) }
const AUTH: &str = r#"CREATE TABLE auth_sessions(client_label TEXT,revoked_at TEXT,scopes TEXT);INSERT INTO auth_sessions VALUES('PC map (read only)',NULL,'["orchestration:read"]');
 INSERT INTO projection_projects VALUES('p','C:/Synthetic',NULL,NULL,NULL,'Example',NULL,NULL,NULL);
 INSERT INTO orchestration_v2_projection_threads VALUES
 ('a','Alpha chat','p','{}',NULL,NULL,NULL,'2027-01-01T00:01:00Z'),
 ('b','Beta chat','p','{}',NULL,NULL,NULL,'2027-01-01T00:01:00Z'),
 ('c','Helper of A','p','{"lineage":{"parentThreadId":"a"}}',NULL,NULL,NULL,'2027-01-01T00:01:00Z');"#;
fn setup() -> (Fixture, Db, Fake) {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec(SCHEMA);
    db.exec(AUTH);
    let fake = Fake::start(&f, json!([row("a"), row("b"), row("c")]));
    (f, db, fake)
}
fn doubles(m: &Map) -> usize { let mut s = HashSet::new(); m.things.iter().filter(|t| !s.insert(&t.id)).count() }
fn shell_of(m: &Map) -> String { m.sources["shell"].status.to_owned() }
type Ev = Vec<(f64, String)>;
// Record only changes of the watched text.
fn note(log: &mut Ev, t: Instant, s: String) { if log.last().is_none_or(|(_, x)| *x != s) { log.push((t.elapsed().as_secs_f64(), s)) } }
fn at(fake: &Fake, ms: u64, f: impl FnOnce(&Fake) + Send + 'static) { let k = fake.clone(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(ms)); f(&k) }); }
fn sec(n: u64) -> Duration { Duration::from_secs(n) }

fn order(log: &Ev) -> Vec<&str> { log.iter().map(|(_, s)| s.as_str()).collect() }

/// A feed that worked and then dropped is joined again at once, so a change isn't seconds late. One that keeps dropping is
/// left alone for a while between tries.
#[test]
fn a_dropped_feed_is_joined_again_at_once_but_not_over_and_over() {
    let (f, _db, fake) = setup();
    at(&fake, 5000, |k| k.cut());
    at(&fake, 5100, |k| k.heal());
    let (t, mut log) = (Instant::now(), vec![]);
    f.collector().watch(sec(12), |m| { note(&mut log, t, shell_of(m)); Ok(()) }).unwrap();
    println!("feed: {log:?}");
    let cut = log.iter().position(|(at, s)| *at > 4.5 && s != "ok").expect("no cut seen");
    let back = log[cut..].iter().find(|(_, s)| s == "ok").expect("never back").0;
    assert!(back - log[cut].0 < 1.5, "back after {:.2} s", back - log[cut].0);

    let (f, _db, fake) = setup();
    fake.cut();
    f.collector().watch(sec(10), |_| Ok(())).unwrap();
    let joined = fake.0.subs.load(Ordering::SeqCst);
    println!("joined {joined} times in 10 s while it kept dropping");
    assert!(joined <= 5, "joined {joined} times");
}

#[test]
fn a_failed_live_refresh_wakes_the_reader_and_the_next_watch_recovers() {
    let (f, _db, fake) = setup();
    let mut c = f.collector();
    c.queue = |p| {
        let bytes = fs::read(p).map_err(error)?;
        assert_ne!(bytes, b"stop this refresh");
        Ok(bytes)
    };
    let (mut changed, ask) = (None, c.ask.clone());
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        c.watch(sec(20), |m| {
            if changed.is_none() && shell_of(m) == "ok" {
                changed = Some(Instant::now());
                f.put("AppData/Local/Rocker Map/sources/jobs.json", "stop this refresh");
                ask.now();
            }
            Ok(())
        })
    }));
    let elapsed = changed.expect("no live map").elapsed();
    // The regular check comes 10 s after the last one, so this one can only be the one that was asked for.
    assert!(failed.is_err() && elapsed < sec(8), "worker failure took {elapsed:?}");
    let mut live = false;
    f.collector().watch(sec(0), |m| { live = shell_of(m) == "ok"; Ok(()) }).unwrap();
    assert!(live && fake.0.subs.load(Ordering::SeqCst) >= 2);
    println!("live refresh failed after {elapsed:?}, next watch live");
}

/// F5 says it reads everything again, so it can't leave out what was read a moment ago: a chat's new folder that the feed
/// doesn't tell, and a session outside T3.
#[test]
fn asked_for_everything_is_read_again() {
    let (f, db, _fake) = setup();
    let home = f.0.to_string_lossy().replace('\\', "/").replace('\'', "''");
    let id = "00000000-0000-0000-0000-0000000000c3";
    f.put(&format!(".codex/sessions/2027/01/01/rollout-{id}.jsonl"), "PRIVATE");
    let code = Db::new(&f.0.join(".codex/state_5.sqlite"));
    code.exec("CREATE TABLE threads(id TEXT PRIMARY KEY,rollout_path TEXT,cwd TEXT,name TEXT,title TEXT,created_at INTEGER,updated_at INTEGER,source TEXT,archived INTEGER,updated_at_ms INTEGER);");
    code.exec(&format!("INSERT INTO threads VALUES('{id}','{home}/.codex/sessions/2027/01/01/rollout-{id}.jsonl','{home}/elsewhere','PRIVATE','PRIVATE',1780000000,1780000001,'cli',0,1780000001000);"));
    // Three changes that move no time the reader looks at: a chat's title, a Codex session's folder, and a new helper of a
    // Claude session that was quiet for two hours.
    let moved = "00000000-0000-0000-0000-0000000000d4";
    f.put(&format!(".codex/sessions/2027/01/01/rollout-{moved}.jsonl"), "PRIVATE");
    code.exec(&format!("INSERT INTO threads VALUES('{moved}','{home}/.codex/sessions/2027/01/01/rollout-{moved}.jsonl','{home}/first','PRIVATE','PRIVATE',1780000000,1780000001,'cli',0,1780000001000);"));
    let claude = "00000000-0000-0000-0000-0000000000e5";
    let folder = format!(".claude/projects/{}", outside::encoded(&format!("{home}/somewhere").to_lowercase()));
    f.put(&format!("{folder}/{claude}.jsonl"), "PRIVATE");
    File::options().write(true).open(f.0.join(format!("{folder}/{claude}.jsonl"))).unwrap().set_modified(std::time::SystemTime::now() - sec(7200)).unwrap();
    let still = |m: &Map| -> Vec<&str> {
        let codex = m.things.iter().find(|t| t.id == format!("codex:{moved}")).unwrap();
        [("the title", get(m, "chat:demo:b").name == "Beta chat"), ("the folder", codex.name.starts_with("first ")), ("the helper", !m.things.iter().any(|t| t.id == format!("claude:{claude}:new")))]
            .into_iter().filter(|x| x.1).map(|x| x.0).collect()
    };
    let mut old = vec![];
    let mut c = f.collector();
    let ask = c.ask.clone();
    let there = |m: &Map| m.things.iter().any(|t| t.id == format!("codex:{id}"));
    let (begun, mut asked, mut chat, mut session) = (Instant::now(), None, None, None);
    c.watch(sec(9), |m| {
        if asked.is_none() && shell_of(m) == "ok" {
            assert!(there(m) && get(m, "chat:demo:a").name != "Private chat");
            db.exec(&format!("INSERT INTO orchestration_v2_projection_provider_sessions VALUES('a','{{\"cwd\":\"{home}/Life/Top\"}}');"));
            assert_eq!(still(m), ["the title", "the folder", "the helper"]);
            db.exec("UPDATE orchestration_v2_projection_threads SET title='Better chat' WHERE thread_id='b';");
            code.exec(&format!("UPDATE threads SET archived=1 WHERE id='{id}';UPDATE threads SET cwd='{home}/second' WHERE id='{moved}';"));
            f.put(&format!("{folder}/{claude}/subagents/agent-new.jsonl"), "PRIVATE");
            ask.now();
            asked = Some(Instant::now());
        } else if let Some(at) = asked {
            if chat.is_none() && get(m, "chat:demo:a").name == "Private chat" { chat = Some(at.elapsed()) }
            if session.is_none() && !there(m) { session = Some(at.elapsed()) }
            if at.elapsed() < sec(5) { old = still(m) }
        }
        Ok(())
    }).unwrap();
    println!("asked after {:?}: the chat's folder {chat:?}, the session {session:?}", asked.map(|a| a - begun));
    assert!(old.is_empty(), "still as it was: {old:?}");
    assert!(chat.is_some_and(|t| t < sec(5)) && session.is_some_and(|t| t < sec(5)), "chat {chat:?}, session {session:?}");
}

/// Cut off, and T3 healthy a second later: shown at once, and live again by itself.
#[test]
fn r01_comes_back_by_itself() {
    let (f, _db, fake) = setup();
    at(&fake, 3000, |k| k.cut());
    at(&fake, 4000, |k| k.heal());
    let (t, mut log, mut dup, mut heard, mut age) = (Instant::now(), vec![], 0, vec![], None);
    let s = f.collector().watch(sec(14), |m| {
        dup += doubles(m);
        if m.sources["shell"].status != "ok" { heard.push(m.sources["shell"].time) }
        else if let Some(at) = heard.last() { age.get_or_insert(now() - at); }
        note(&mut log, t, shell_of(m));
        Ok(())
    }).unwrap();
    assert_eq!(order(&log), ["ok", "unknown", "ok"], "{log:?}");
    assert!(log[1].0 < 4.5, "the cut showed late: {log:?}");
    // T3 is back at 4 s. The map tries every 3 s, so it's live again within 5 s of that.
    assert!(log[2].0 < 9.0, "slow to come back: {log:?}");
    // While it's gone, "last heard" stays where it was, however few maps come.
    assert!(heard.windows(2).all(|w| w[0] == w[1]) && age.is_some_and(|a| a >= 2), "last heard {heard:?}, {age:?} s before it was back");
    assert_eq!((dup, s.feeds, s.matched), (0, 2, 3));
}
/// A slow queue or index check can't hide that T3 is gone.
static SLOW: AtomicU64 = AtomicU64::new(0);
#[test]
fn r02_cut_while_a_check_is_slow() {
    let (f, _db, fake) = setup();
    let mut c = f.collector();
    c.queue = |p| { std::thread::sleep(Duration::from_millis(SLOW.load(Ordering::SeqCst))); fs::read(p).map_err(error) };
    let (t, mut log) = (Instant::now(), vec![]);
    let cut = Arc::new(Mutex::new(0.0));
    let when = cut.clone();
    at(&fake, 5_000, |_| SLOW.store(7000, Ordering::SeqCst));
    at(&fake, 12_000, move |k| { *when.lock().unwrap() = t.elapsed().as_secs_f64(); k.cut() });
    c.watch(sec(15), |m| { note(&mut log, t, shell_of(m)); Ok(()) }).unwrap();
    let cut = *cut.lock().unwrap();
    assert_eq!(log[1].1, "unknown", "{log:?}");
    assert!(log[1].0 - cut < 1.0, "cut at {cut:.1}: {log:?}");
}
/// Quiet isn't gone: T3 answers a ping, so the map stays live.
#[test]
fn r03_quiet_stays_live() {
    let (f, _db, fake) = setup();
    let (t, mut log) = (Instant::now(), vec![]);
    let s = f.collector().watch(sec(13), |m| { note(&mut log, t, shell_of(m)); Ok(()) }).unwrap();
    assert_eq!(order(&log), ["ok"], "{log:?}");
    assert_eq!(s.feeds, 1);
    assert!(!fake.0.asked.lock().unwrap().iter().any(|a| a.contains("Exit")));
}
/// Open but frozen: said within seconds, never holds the reader past its time, and live again once it thaws.
#[test]
fn r12_frozen_then_thawed() {
    let (f, _db, fake) = setup();
    at(&fake, 1000, |k| k.0.frozen.store(true, Ordering::SeqCst));
    at(&fake, 11_000, |k| k.0.frozen.store(false, Ordering::SeqCst));
    let (t, mut log) = (Instant::now(), vec![]);
    f.collector().watch(sec(22), |m| { note(&mut log, t, shell_of(m)); Ok(()) }).unwrap();
    assert_eq!(order(&log), ["ok", "unknown", "ok"], "{log:?}");
    assert!(log[1].0 < 8.5, "{log:?}");
    let (f, _db, fake) = setup();
    at(&fake, 500, |k| k.0.frozen.store(true, Ordering::SeqCst));
    let t = Instant::now();
    f.collector().watch(sec(3), |_| Ok(())).unwrap();
    assert!(t.elapsed() < sec(6), "asked for 3 s, took {:?}", t.elapsed());
}
#[test]
fn feed_ping_after_a_slow_rules_read() {
    let (f, _db, fake) = setup();
    let (t, mut log) = (Instant::now(), vec![]);
    feed::SLOW_RULES.set(true);
    let stats = f.collector().watch(sec(12), |m| {
        note(&mut log, t, shell_of(m));
        Ok(())
    }).unwrap();
    assert!(!feed::SLOW_RULES.get());
    assert_eq!(order(&log), ["ok"], "{log:?}");
    assert_eq!(stats.feeds, 1);
    let pings = fake.0.pings.lock().unwrap();
    assert!(pings.len() >= 2 && pings[0] - t >= sec(5), "{pings:?}");
    println!("First ping after {:?}, one feed, {} pings", pings[0] - t, pings.len());
}

#[test]
fn feed_ping_repeated_requests_do_not_extend_the_silence_limit() {
    let (f, _db, fake) = setup();
    let mut live = None;
    let mut lost = None;
    f.collector().watch(sec(8), |m| {
        if shell_of(m) == "ok" {
            live.get_or_insert_with(Instant::now);
            fake.0.frozen.store(true, Ordering::SeqCst);
        } else if lost.is_none() {
            lost = Some((Instant::now(), m.sources["shell"].reason.clone()));
        }
        Ok(())
    }).unwrap();
    fake.0.frozen.store(false, Ordering::SeqCst);
    let (at, reason) = lost.expect("the silent feed stayed connected");
    let pings = fake.0.pings.lock().unwrap();
    assert_eq!(reason.as_deref(), Some("T3 stopped answering. Using the local database."));
    let took = at - live.unwrap();
    println!("Fallback after {took:?}, {:?} after the first unanswered ping", at - pings[0]);
    assert!((3.8..7.0).contains(&took.as_secs_f64()), "{took:?}");
}

/// T3's feed names one request per chat. The oldest one that blocks is what he's shown.
#[test]
fn r04_two_requests_at_once() {
    let ask = |kind: &str, at: &str, cap: &str| format!("('a','pending',NULL,'{kind}','{{\"createdAt\":\"2027-01-01T{at}:00Z\",\"responseCapability\":{{\"type\":\"{cap}\"}}}}',NULL)");
    let ten = records::date("2027-01-01T10:00:00Z").unwrap();
    for (label, rows, summary, waits, asked) in [
        ("two approvals", vec![ask("command", "10:00", "live"), ask("command", "10:05", "live")], json!({"kind":"command","blocking":true,"createdAt":"2027-01-01T10:05:00Z"}), true, false),
        ("a question that blocks, then one that doesn't", vec![ask("user_input", "10:00", "live"), ask("user_input", "10:05", "message")], json!({"kind":"user_input","blocking":false,"createdAt":"2027-01-01T10:05:00Z"}), true, true),
        ("a question, then a sign-in refresh", vec![ask("user_input", "10:00", "live"), ask("auth_refresh", "10:05", "live")], json!({"kind":"auth_refresh","blocking":true,"createdAt":"2027-01-01T10:05:00Z"}), true, false),
        ("only a question that doesn't block", vec![ask("user_input", "10:05", "message")], json!({"kind":"user_input","blocking":false,"createdAt":"2027-01-01T10:05:00Z"}), false, true),
    ] {
        let (f, db, fake) = setup();
        db.exec(&format!("INSERT INTO orchestration_v2_projection_runtime_requests VALUES {};", rows.join(",")));
        let mut a = row("a");
        a["pendingRuntimeRequest"] = summary;
        a["status"] = "running".into();
        *fake.0.rows.lock().unwrap() = json!([a, row("b"), row("c")]);
        let show = |m: &Map| { let t = get(m, "chat:demo:a"); (t.state == "waiting on him", t.fact("waiting_since").and_then(|f| f.value.as_i64()), t.fact("asked_you").is_some()) };
        let want = (waits, waits.then_some(ten), asked);
        let saved = show(&f.collector().refresh().unwrap());
        assert_eq!((saved.0, saved.1), (want.0, want.1), "{label}, database");
        let mut live = None;
        f.collector().watch(sec(0), |m| { live = Some(show(m)); Ok(()) }).unwrap();
        assert_eq!(live, Some(want), "{label}, live");
    }
}
/// One of two answered, then the last one answered while T3 was away.
#[test]
fn r05_answered_live_and_while_apart() {
    let (f, db, fake) = setup();
    db.exec("INSERT INTO orchestration_v2_projection_runtime_requests VALUES('a','pending',NULL,'command','{\"createdAt\":\"2027-01-01T10:00:00Z\"}','1'),('a','pending',NULL,'command','{\"createdAt\":\"2027-01-01T10:05:00Z\"}','2');");
    let mut a = row("a");
    a["pendingRuntimeRequest"] = json!({"kind":"command","blocking":true,"createdAt":"2027-01-01T10:05:00Z"});
    *fake.0.rows.lock().unwrap() = json!([a, row("b"), row("c")]);
    let show = |m: &Map| { let t = get(m, "chat:demo:a"); format!("{} open {} {}", t.state, t.fact("open_requests").unwrap().value, shell_of(m)) };
    let mut c = f.collector();
    let (t, mut log, mut step) = (Instant::now(), vec![], 0);
    c.watch(sec(5), |m| {
        note(&mut log, t, show(m));
        if step == 0 && shell_of(m) == "ok" {
            step = 1;
            db.exec("UPDATE orchestration_v2_projection_runtime_requests SET status='resolved',resolved_at='x' WHERE node_id='2';");
            fake.patch("a", json!({"pendingRuntimeRequest":{"kind":"command","blocking":true,"createdAt":"2027-01-01T10:00:00Z"}}));
        }
        Ok(())
    }).unwrap();
    assert!(log.iter().all(|(_, s)| s.starts_with("waiting on him")), "{log:?}");
    assert_eq!(log.last().unwrap().1, "waiting on him open 1 ok", "{log:?}");
    at(&fake, 1500, |k| { *k.0.rows.lock().unwrap() = json!([row("a"), row("b"), row("c")]); k.cut() });
    at(&fake, 4000, |k| k.heal());
    let (t, mut log, mut step) = (Instant::now(), vec![], 0);
    c.watch(sec(13), |m| {
        note(&mut log, t, show(m));
        if shell_of(m) != "ok" && step == 0 { step = 1; db.exec("UPDATE orchestration_v2_projection_runtime_requests SET status='resolved',resolved_at='x';"); }
        Ok(())
    }).unwrap();
    assert_eq!(log.last().unwrap().1, "idle open 0 ok", "{log:?}");
}
/// A new name, a deleted parent, and an archived chat all show within seconds.
#[test]
fn r06_rename_archive_delete_while_live() {
    let (f, db, fake) = setup();
    let (mut t, mut seen, mut step) = (Instant::now(), None, 0);
    f.collector().watch(sec(5), |m| {
        if step == 0 {
            (step, t) = (1, Instant::now());
            db.exec("UPDATE orchestration_v2_projection_threads SET title='Renamed chat',updated_at='2027-01-01T00:02:00Z' WHERE thread_id='b';");
            fake.patch("b", json!({"title":"Renamed chat","updatedAt":"2027-01-01T00:02:00Z"}));
        }
        if seen.is_none() && get(m, "chat:demo:b").name == "Renamed chat" { seen = Some(t.elapsed()) }
        Ok(())
    }).unwrap();
    assert!(seen.is_some_and(|s| s < sec(2)), "the new name took {seen:?}");
    let (mut step, mut last) = (0, vec![]);
    f.collector().watch(sec(6), |m| {
        last = m.things.iter().filter(|t| t.id.starts_with("chat:")).map(|t| (t.id.clone(), t.parent.clone())).collect();
        if step == 0 {
            step = 1;
            db.exec("UPDATE orchestration_v2_projection_threads SET deleted_at='2027-01-01T00:03:00Z' WHERE thread_id='a';UPDATE orchestration_v2_projection_threads SET archived_at='2027-01-01T00:03:00Z' WHERE thread_id='b';");
            fake.send(json!([{"kind":"thread.removed","sequence":3,"location":"active","threadId":"a"}]));
            fake.send(json!([{"kind":"thread.updated","sequence":4,"location":"archive","thread":row("b")}]));
        }
        Ok(())
    }).unwrap();
    assert!(!last.iter().any(|(id, parent)| id == "chat:demo:a" || parent.as_deref() == Some("chat:demo:a")), "{last:?}");
}
/// A helper stays private after its private parent is deleted, also when the map is opened again.
#[test]
fn r07_private_parent_deleted() {
    let (f, db, _fake) = setup();
    db.exec("INSERT INTO orchestration_v2_projection_threads VALUES('x','Orchard matters','p','{}',NULL,NULL,NULL,'2027-01-01T00:01:00Z'),('y','SENSITIVE child title','p','{\"lineage\":{\"parentThreadId\":\"x\"}}',NULL,NULL,NULL,'2027-01-01T00:01:00Z');");
    let mut old = f.collector();
    let safe = |m: &Map| !serde_json::to_string(m).unwrap().contains("SENSITIVE");
    assert!(safe(&old.refresh().unwrap()));
    db.exec("UPDATE orchestration_v2_projection_threads SET deleted_at='2027-01-01T00:03:00Z' WHERE thread_id='x';");
    assert!(safe(&old.refresh().unwrap()), "same run");
    assert!(safe(&f.collector().refresh().unwrap()), "map opened again");
}
/// A refused save is tried again, and nothing T3 adds later ends the feed for good.
#[test]
fn r08_a_blocked_save_and_new_event_kinds() {
    let (f, _db, fake) = setup();
    at(&fake, 1500, |k| k.patch("a", json!({"pendingRuntimeRequest":{"kind":"command","blocking":true,"createdAt":"2027-01-01T10:05:00Z"}})));
    let out = f.0.join("map.json");
    f.collector().refresh().unwrap().save(&out).unwrap();
    // Held open without sharing deletes, as many Windows programs do.
    use std::os::windows::fs::OpenOptionsExt;
    let hold = OpenOptions::new().read(true).share_mode(3).open(&out).unwrap();
    // Hold for at least 3.5 seconds and through the first real attempt. A
    // delayed Windows rename must not silently skip the fault this exercises.
    let mut first = Some(hold.try_clone().unwrap());
    std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(3500)); drop(hold) });
    let t = Instant::now();
    let s = f.collector().watch(sec(6), |m| {
        let began = t.elapsed();
        let result = m.save(&out);
        eprintln!("save began {began:?}, took {:?}, refused {}", t.elapsed()-began, result.is_err());
        if let Some(file) = first.take() {
            assert!(result.is_err());
            drop(file);
        }
        result
    }).unwrap();
    assert!(t.elapsed() >= sec(6) && s.refused_saves > 0, "{s:?}");
    assert!(fs::read_to_string(&out).unwrap().contains("waiting on him"), "the change never reached the file");
    for (kind, want) in [("thread.pinned", vec!["ok"]), ("snapshot-required", vec!["ok", "unknown", "ok"])] {
        let (f, _db, fake) = setup();
        at(&fake, 1500, move |k| k.send(json!([{"kind":kind,"sequence":9}])));
        let (t, mut log) = (Instant::now(), vec![]);
        f.collector().watch(sec(8), |m| { note(&mut log, t, shell_of(m)); Ok(()) }).unwrap();
        assert_eq!(order(&log), want, "{kind}: {log:?}");
    }
}
/// A burst of changes and slow saves never delay a question to him.
#[test]
fn r09_burst_with_a_slow_save() {
    for save in [50u64, 390] {
        let (f, _db, fake) = setup();
        let (t, mut seen) = (Instant::now(), None);
        let sent = Arc::new(Mutex::new(0.0));
        let when = sent.clone();
        at(&fake, 1500, move |k| {
            for i in 0..40 {
                let s = if i % 2 == 0 { "running" } else { "waiting" };
                k.patch(if i % 4 < 2 { "a" } else { "b" }, json!({"activityRunStatus":s,"status":s,"activityRunStartedAt":"2027-01-02T00:00:00Z"}));
            }
            k.patch("c", json!({"pendingRuntimeRequest":{"kind":"command","blocking":true,"createdAt":"2027-01-01T10:05:00Z"}}));
            *when.lock().unwrap() = t.elapsed().as_secs_f64();
        });
        f.collector().watch(sec(7), |m| {
            std::thread::sleep(Duration::from_millis(save));
            if seen.is_none() && get(m, "chat:demo:c").state == "waiting on him" { seen = Some(t.elapsed().as_secs_f64()) }
            Ok(())
        }).unwrap();
        let took = seen.expect("the question never showed") - *sent.lock().unwrap();
        assert!(took < 2.0, "{took:.1} s with saves of {save} ms");
    }
}
/// It changes nothing of T3's or his, and the sign-in never reaches the map.
#[test]
fn r10_only_reads() {
    let (f, db, fake) = setup();
    fn tree(p: &Path, out: &mut BTreeMap<String, (u64, u64)>) {
        for e in fs::read_dir(p).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { tree(&p, out) } else {
                let mut h = DefaultHasher::new();
                fs::read(&p).unwrap().hash(&mut h);
                out.insert(p.to_string_lossy().into(), (h.finish(), e.metadata().unwrap().len()));
            }
        }
    }
    db.exec("PRAGMA journal_mode=WAL;UPDATE projection_projects SET title='Example 2';");
    let (mut a, mut b, mut text) = (BTreeMap::new(), BTreeMap::new(), String::new());
    tree(&f.0, &mut a);
    f.collector().watch(sec(11), |m| { text = serde_json::to_string(m).unwrap(); Ok(()) }).unwrap();
    tree(&f.0, &mut b);
    // The only new files are both of Map's privacy markers. Neither contains any names.
    for dir in ["Local", "Roaming"] {
        let marker = f.0.join("AppData").join(dir).join("Rocker Map").join("private-names-used.txt");
        assert_eq!(fs::read_to_string(&marker).unwrap(), "This PC has had settings that say which chats are private. If those are ever missing, the map hides every chat's name.\r\n");
        let key = marker.to_string_lossy().into_owned();
        assert!(a.insert(key.clone(), b[&key]).is_none());
    }
    let check = |files: &BTreeMap<String, (u64, u64)>| {
        assert!(a.keys().eq(files.keys()), "unexpected change to fixture files");
        for (path, digest) in &a {
            if !path.ends_with("-shm") { assert_eq!(&files[path], digest, "{path}"); }
        }
    };
    check(&b);
    f.collector().refresh().unwrap();
    b.clear();
    tree(&f.0, &mut b);
    check(&b);
    assert!(!text.contains("FAKE-REVIEW"));
    let asked = fake.0.asked.lock().unwrap();
    assert!(asked.iter().all(|a| a.starts_with("GET /api/orchestration/shell ") || a.starts_with("GET /ws?") || a.contains("subscribeShell") || a.contains("\"Ack\"")), "{asked:?}");
}
/// T3 restarts on another port: found again without help, and an old run isn't shown as running.
static BORN: AtomicU64 = AtomicU64::new(1798761600000);
#[test]
fn r11_t3_restarts_on_a_new_port() {
    let (f, db, fake) = setup();
    db.exec("INSERT INTO orchestration_v2_projection_runs VALUES('a','running','2027-01-02T00:00:00Z',1);");
    let mut a = row("a");
    for (k, v) in [("status", "running"), ("activityRunStatus", "running"), ("activityRunStartedAt", "2027-01-02T00:00:00Z")] { a[k] = v.into() }
    *fake.0.rows.lock().unwrap() = json!([a, row("b"), row("c")]);
    let mut c = f.collector();
    c.start = || Ok(Some(BORN.load(Ordering::SeqCst) as i64));
    let (t, mut log, mut dup, mut second) = (Instant::now(), vec![], 0, None);
    c.watch(sec(14), |m| {
        dup += doubles(m);
        note(&mut log, t, format!("{} {}", shell_of(m), get(m, "chat:demo:a").state));
        if second.is_none() {
            at(&fake, 2000, |k| { BORN.store(1799000000000, Ordering::SeqCst); k.cut() });
            second = Some(Fake::start(&f, json!([row("a"), row("b"), row("c")])));
        }
        Ok(())
    }).unwrap();
    assert_eq!(log[0].1, "ok running", "{log:?}");
    let end = &log.last().unwrap().1;
    assert!(end.starts_with("ok ") && !end.ends_with("running"), "{log:?}");
    assert_eq!((dup, second.unwrap().0.subs.load(Ordering::SeqCst)), (0, 1));
}
/// One edit can change several files or move one, and only the first is in `fileName`. A chat for each kind, with a helper under it.
#[test]
fn privacy_every_file_of_an_edit_counts() {
    let (f, db, _fake) = setup();
    let life = f.0.join("Life/Top/letter.md").to_string_lossy().into_owned();
    let open = f.0.join("Projects/alpha/lib.rs").to_string_lossy().into_owned();
    let own = f.0.join("Life/Open-Docs/plan.md").to_string_lossy().into_owned();
    let short = life[2..].replace('\\', "/");
    let one = |path: &str| json!({"path": path, "kind": "update", "diff": life});
    let moved = |old: &str, new: &str| json!({"fileName": new, "changes": [{"path": new, "oldPath": old}]});
    let kinds = [
        ("second of three", true, json!({"fileName": open, "changes": [one(&open), one(&life), one(&open)]})),
        ("last of three", true, json!({"fileName": open, "changes": [one(&open), one(&open), one(&life)]})),
        ("moved out of Life", true, moved(&life, &open)),
        ("moved into Life", true, json!({"fileName": open, "changes": [{"path": life, "oldPath": open}]})),
        ("only a name", true, json!({"fileName": life})),
        ("a name and an empty list", true, json!({"fileName": life, "changes": []})),
        ("changes is an object", true, json!({"fileName": life, "changes": {"a\"b.c": {"path": open}}})),
        ("changes is text", true, json!({"fileName": life, "changes": "none"})),
        ("changes is empty", true, json!({"fileName": life, "changes": null})),
        ("things that aren't edits in the list", true, json!({"fileName": open, "changes": [null, "x", 7, ["y"], {"path": 5}, one(&life)]})),
        ("no name at all", true, json!({"changes": [one(&open), one(&life)]})),
        ("Open-Docs and Life", true, json!({"fileName": own, "changes": [one(&own), one(&life)]})),
        ("out of Open-Docs and into Life", true, moved(&own, &life)),
        ("without a drive", true, json!({"fileName": short})),
        ("drive as a folder", true, json!({"fileName": format!("/c{short}")})),
        ("slash before the drive", true, json!({"fileName": format!("/C:{short}")})),
        ("the long Windows form", true, json!({"fileName": open, "changes": [one(&open), one(&format!(r"\\?\{life}"))]})),
        ("a folder whose name starts with Open-Docs", true, json!({"fileName": f.0.join("Life/Open-Docs-other/a.md")})),
        ("a dot in it", true, json!({"fileName": life.replace(r"\Life\", r"\.\Life\")})),
        ("two slashes", true, json!({"fileName": short.replace("/Life/", "//Life//")})),
        ("from another PC", true, json!({"fileName": format!("//laptop/c${short}")})),
        ("from another PC's share", true, json!({"fileName": format!("//laptop{short}")})),
        ("the long form of a share", true, json!({"fileName": format!(r"\\?\UNC\laptop{}", short.replace('/', r"\"))})),
        ("WSL's own share", true, json!({"fileName": format!("//wsl.localhost/Ubuntu/mnt/c{short}")})),
        ("a project on a share", false, json!({"fileName": "//laptop/work/alpha/src/main.rs"})),
        ("a link", true, json!({"fileName": format!("file:///C:{short}")})),
        ("a link with a number for the colon", true, json!({"fileName": format!("file:///c%3A{short}")})),
        ("a link with a number for a letter of Life", true, json!({"fileName": open, "changes": [one(&open), one(&format!("file:///C:{}", short.replace("/Life/", "/%4Cife/")))]})),
        ("a link with numbers for the backslashes", true, json!({"fileName": format!("file:///C:{}", short.replace('/', "%5C"))})),
        ("a link with numbers for the slashes", true, json!({"fileName": format!("file:///C:{}", short.replace('/', "%2F"))})),
        ("a link to this PC", true, json!({"fileName": format!("file://localhost/C:{short}")})),
        ("a link with one slash", true, json!({"fileName": format!("file:/C:{short}")})),
        ("a link to an open file, 50% of it", false, json!({"fileName": "file:///D:/work/50%/100%zz.md"})),
        ("a link into Open-Docs", false, json!({"fileName": format!("file:///C:{}", own[2..].replace('\\', "/").replace('-', "%2D"))})),
        ("from his own folder, as C: without a slash", true, json!({"fileName": "C:Life/Top/letter.md"})),
        ("from ~", true, json!({"fileName": "~/Life/Top/letter.md"})),
        ("from ~, into Open-Docs", false, json!({"fileName": "~/Life/Open-Docs/plan.md"})),
        ("from ~, a project's own life", false, json!({"fileName": "~/Projects/alpha/life/cell.rs"})),
        ("a copy on another drive", true, json!({"fileName": format!("D:{short}")})),
        ("from his own folder, into Life", true, json!({"fileName": open, "changes": [one(&open), one("./Life/Top/letter.md")]})),
        ("from his own folder, into Open-Docs", false, json!({"fileName": "Life/Open-Docs/plan.md"})),
        ("up and into Life", true, json!({"fileName": format!("..{short}")})),
        ("up and into Open-Docs", false, json!({"fileName": format!("..{}", own[2..].replace('\\', "/"))})),
        ("a project's own life folder, from the project", false, json!({"fileName": "life/cell.rs"})),
        ("nobody knows from where, into Life", true, json!({"fileName": "../Life/Top/letter.md"})),
        ("nobody knows from where, into Open-Docs", false, json!({"fileName": "../../Life/Open-Docs/readme.md"})),
        ("nobody knows from where, with no Life in it", false, json!({"fileName": "../lifelike/a.md"})),
        ("a made-up home inside a project", false, json!({"fileName": format!("C:/Projects/fixtures{short}")})),
        ("up and out of Open-Docs", true, json!({"fileName": f.0.join("Life/Open-Docs/../Top/a.md")})),
        ("open files only", false, json!({"fileName": open, "changes": [one(&open), moved(&open, &open)]})),
        ("Open-Docs only", false, json!({"fileName": own, "changes": [one(&own), {"path": own, "oldPath": open}]})),
        ("open, and text", false, json!({"fileName": open, "changes": "text", "diffStr": life})),
        ("open, and an object", false, json!({"fileName": open, "changes": {"a\"b.c": {"path": open}}, "diffStr": life})),
        ("a folder of that name in a project", false, json!({"fileName": f.0.join("Projects/alpha/life/cell.rs")})),
        ("nothing in it", false, json!({})),
    ];
    let threads = "INSERT INTO orchestration_v2_projection_threads VALUES";
    db.exec(&format!("INSERT INTO projection_projects VALUES('home','{}',NULL,NULL,NULL,'Home',NULL,NULL,NULL);", f.0.display()));
    for (i, (what, ..)) in kinds.iter().enumerate() {
        let project = if what.starts_with("from his own") { "home" } else if what.starts_with("nobody") { "none" } else { "p" };
        db.exec(&format!(r#"{threads}('w{i}','Writes {i}','{project}','{{}}',NULL,NULL,NULL,'2027-01-01T00:01:00Z'),('h{i}','Helps {i}','p','{{"lineage":{{"parentThreadId":"w{i}"}}}}',NULL,NULL,NULL,'2027-01-01T00:01:00Z');"#));
    }
    let mut c = f.collector();
    let wrong = |m: &Map, before: bool| {
        assert_eq!(m.sources["t3"].status, "ok", "{:?}", m.sources["t3"].reason);
        (0..kinds.len()).filter(|i| ["w", "h"].iter().any(|k| {
            (get(m, &format!("chat:demo:{k}{i}")).name == "Private chat") != (kinds[*i].1 && !before)
        })).map(|i| kinds[i].0).collect::<Vec<_>>()
    };
    assert_eq!(wrong(&c.refresh().unwrap(), true), [""; 0], "before any edit");
    for (i, (_, _, item)) in kinds.iter().enumerate() {
        db.exec(&format!("INSERT INTO orchestration_v2_projection_turn_items VALUES('w{i}','file_change','completed','{}');", item.to_string().replace('\'', "''")));
    }
    c.cache.get_mut("t3").unwrap().source.checked = 0;
    let (open_map, first_read) = (wrong(&c.refresh().unwrap(), false), wrong(&f.collector().refresh().unwrap(), false));
    assert!(open_map.is_empty() && first_read.is_empty(), "wrong on an open map: {open_map:?}\nwrong on a first read: {first_read:?}");
}

/// T3 saves an edit when it starts, and fills it in where it stands. In a busy chat hundreds of records can come in between.
#[test]
fn privacy_an_edit_finished_much_later_is_seen() {
    let (f, db, _fake) = setup();
    let items = "orchestration_v2_projection_turn_items";
    let life = f.0.join("Life/Top/letter.md").to_string_lossy().into_owned();
    let edit = |path: &str| json!({"fileName": "D:/work/a.rs", "changes": [{"path": "D:/work/a.rs"}, {"path": path}]}).to_string().replace('\'', "''");
    let mut c = f.collector();
    let mut hidden = || {
        if let Some(t3) = c.cache.get_mut("t3") { t3.source.checked = 0 }
        let m = c.refresh().unwrap();
        assert_eq!(m.sources["t3"].status, "ok", "{:?}", m.sources["t3"].reason);
        ["a", "b", "c"].into_iter().filter(|id| get(&m, &format!("chat:demo:{id}")).name == "Private chat").collect::<String>()
    };
    // One was there when the map opened, and one starts later.
    db.exec(&format!("INSERT INTO {items} VALUES('a','file_change','running','{}');", edit("D:/work/b.rs")));
    assert_eq!(hidden(), "");
    db.exec(&format!("INSERT INTO {items} VALUES('b','file_change','pending','{}');", edit("D:/work/b.rs")));
    assert_eq!(hidden(), "");
    db.exec(&format!("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<600) INSERT INTO {items} SELECT 'b','command_execution','completed','{{}}' FROM n;"));
    assert_eq!(hidden(), "");
    db.exec(&format!("UPDATE {items} SET status='completed',payload_json='{}' WHERE thread_id='a' AND type='file_change';", edit(&life)));
    assert_eq!(hidden(), "ac", "the one from before the map opened");
    db.exec(&format!("UPDATE {items} SET status='completed',payload_json='{}' WHERE thread_id='b' AND type='file_change';", edit(&life)));
    assert_eq!(hidden(), "abc", "the one that started later");
}

/// T3's records don't tie an edit to a chat, so one can be there before its chat is. The first read must know of it all the same.
#[test]
fn privacy_an_edit_saved_before_its_chat_is_seen() {
    let life = r#"{"fileName":"C:/Sandbox/a.rs","changes":[{"path":"C:/Sandbox/a.rs"},{"path":"LIFE"}]}"#;
    let (f, db, _fake) = setup();
    let life = life.replace("LIFE", &f.0.join("Life/Top/letter.md").to_string_lossy().replace('\\', "/"));
    let items = "orchestration_v2_projection_turn_items";
    // One is finished when the map opens. The other isn't, and 600 records come after it.
    db.exec(&format!("INSERT INTO {items} VALUES('late','file_change','running','{{}}'),('later','file_change','completed','{life}');
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<600) INSERT INTO {items} SELECT 'b','command_execution','completed','{{}}' FROM n;"));
    let mut c = f.collector();
    c.refresh().unwrap();
    db.exec(&format!("UPDATE {items} SET status='completed',payload_json='{life}' WHERE thread_id='late';
        INSERT INTO orchestration_v2_projection_threads SELECT n,'Its name',project_id,'{{}}',NULL,NULL,NULL,'2027-01-01T00:04:00Z' FROM orchestration_v2_projection_threads,(SELECT 'late' AS n UNION SELECT 'later') WHERE thread_id='b';"));
    c.cache.get_mut("t3").unwrap().source.checked = 0;
    let m = c.refresh().unwrap();
    assert_eq!(["b", "late", "later"].map(|id| get(&m, &format!("chat:demo:{id}")).name.as_str()), ["Beta chat", "Private chat", "Private chat"]);
}
/// A path that starts from the chat's folder starts from the one the chat ran in, which can be another than its project's.
#[test]
fn privacy_a_path_is_followed_from_every_folder_the_chat_ran_in() {
    for table in ["provider_sessions", "checkpoint_scopes"] {
        for first in [false, true] {
            let (f, db, _fake) = setup();
            let home = f.0.to_string_lossy().replace('\\', "/");
            let mut c = f.collector();
            if !first { c.refresh().unwrap(); }
            db.exec(&format!("INSERT INTO orchestration_v2_projection_{table} VALUES('b','{{\"cwd\":\"{home}/Projects/alpha\"}}'),('b','{{\"cwd\":\"{home}\"}}');
                INSERT INTO orchestration_v2_projection_turn_items VALUES('b','file_change','completed','{{\"fileName\":\"Life/Top/a.md\"}}'),('a','file_change','completed','{{\"fileName\":\"life/cell.rs\"}}');"));
            if let Some(t3) = c.cache.get_mut("t3") { t3.source.checked = 0 }
            let m = c.refresh().unwrap();
            assert_eq!(["a", "b"].map(|id| get(&m, &format!("chat:demo:{id}")).name.as_str()), ["Alpha chat", "Private chat"], "{table}, first {first}");
        }
    }
}

/// T3's checkpoints list files from the chat's folder. A project's own folder called life is not his Life.
#[test]
fn a_checkpoint_in_a_projects_own_life_folder_keeps_the_chats_name() {
    for first in [false, true] {
        let (f, db, _fake) = setup();
        let home = f.0.to_string_lossy().replace('\\', "/");
        // Each chat, its project's folder, another folder it ran in, its files, and whether it's private.
        let chats = [
            ("own", "Projects/alpha", None, vec!["life/cell.rs"], false),
            ("deep", "Projects/alpha", None, vec!["src/main.rs", r"src\LIFE\cell.rs"], false),
            ("allowed", "", None, vec!["Life/Open-Docs/plan.md"], false),
            ("mixed", "", None, vec!["life/open-docs/plan.md", "Projects/alpha/main.rs"], false),
            ("his", "", None, vec!["Projects/alpha/main.rs", "Life/Top/a.md"], true),
            ("elsewhere", "Projects/alpha", Some(""), vec!["Life/Top/a.md"], true),
            ("up", "Projects/alpha", None, vec!["../../Life/Top/a.md"], true),
            ("other", "Projects/alpha", None, vec!["../Life/a.md"], true),
        ];
        let mut c = f.collector();
        if !first { c.refresh().unwrap(); }
        for (id, root, ran, files, _) in &chats {
            let files: Vec<_> = files.iter().map(|p| json!({"path": p, "kind": "modified"})).collect();
            db.exec(&format!("INSERT INTO projection_projects VALUES('{id}','{home}/{root}',NULL,NULL,NULL,'Example',NULL,NULL,NULL);
                INSERT INTO orchestration_v2_projection_threads VALUES('{id}','Its name','{id}','{{}}',NULL,NULL,NULL,'2027-01-01T00:04:00Z');
                INSERT INTO orchestration_v2_projection_checkpoints VALUES('{id}','ready','2027-01-01T00:04:00Z','{}');", json!({"files": files})));
            if let Some(ran) = ran { db.exec(&format!("INSERT INTO orchestration_v2_projection_provider_sessions VALUES('{id}','{}');", json!({"cwd": format!("{home}/{ran}")}))) }
        }
        if let Some(t3) = c.cache.get_mut("t3") { t3.source.checked = 0 }
        let m = c.refresh().unwrap();
        assert_eq!(m.sources["t3"].status, "ok", "{:?}", m.sources["t3"].reason);
        let wrong: Vec<_> = chats.iter().filter(|(id, .., private)| (get(&m, &format!("chat:demo:{id}")).name == "Private chat") != *private).map(|c| c.0).collect();
        assert!(wrong.is_empty(), "first {first}: {wrong:?}");
    }
}
/// A chat that works in Open-Docs and writes to the rest of Life by a path that doesn't name it. Only its folder says so, and
/// that's enough today. If that rule is ever loosened for Open-Docs, wrote() has to look at such paths too.
#[test]
fn privacy_a_chat_in_open_docs_that_writes_out_of_it_is_hidden() {
    let (f, db, _fake) = setup();
    let home = f.0.to_string_lossy().replace('\\', "/");
    db.exec(&format!("INSERT INTO orchestration_v2_projection_provider_sessions VALUES('b','{{\"cwd\":\"{home}/Life/Open-Docs\"}}');
        INSERT INTO orchestration_v2_projection_turn_items VALUES('b','file_change','completed','{{\"fileName\":\"../Top/a.md\"}}');"));
    assert_eq!(get(&f.collector().refresh().unwrap(), "chat:demo:b").name, "Private chat");
}
/// Without a write-ahead log, a reader that held one moment would make T3 wait to write. So nothing is held between its queries.
#[test]
fn a_read_without_a_log_leaves_t3_free_between_queries() {
    for first in [false, true] {
        let (f, db) = logged();
        db.lock().unwrap().exec("PRAGMA journal_mode=DELETE;PRAGMA busy_timeout=0;");
        let old = (!first).then(|| { let (got, b) = read_between(&f, None, |_| ()); got.unwrap().unwrap(); b });
        let wrote = Arc::new(Mutex::new(vec![]));
        let w = wrote.clone();
        let (got, _) = read_between(&f, old.as_ref(), move |_| {
            // SAFETY: as in exec(), which would stop here on the 5 that means it's locked.
            let status = unsafe { sqlite3_exec(db.lock().unwrap().0, c"INSERT INTO orchestration_v2_projection_messages VALUES('{}','a','assistant','2027-01-01T00:03:00Z')".as_ptr(), None, null_mut(), null_mut()) };
            w.lock().unwrap().push(status);
        });
        got.unwrap().unwrap();
        let wrote = wrote.lock().unwrap();
        assert!(wrote.len() >= 3 && wrote.iter().all(|s| *s == 0), "first {first}: {wrote:?}");
    }
}
/// The records are swapped for others after the history was picked and before they're opened. What's read from the new ones
/// would be added to the history of the old ones, and a chat that's private in the new ones would show its name.
#[test]
fn privacy_records_swapped_as_a_read_starts_are_read_afresh() {
    let (f, db) = logged();
    db.lock().unwrap().exec("INSERT INTO orchestration_v2_projection_provider_sessions VALUES('a','{}'),('a','{}');");
    let (got, mut old) = read_between(&f, None, |_| ());
    got.unwrap().unwrap();
    assert_eq!(called(&old, "b").as_deref(), Some("Beta chat"));
    // As after a failed read, when the map has no connection open. While it has one, Windows won't let the file be moved.
    old.reader = None;
    let path = f.0.join(".t3/userdata/statev2.sqlite");
    let (other, away) = (f.0.join("other.sqlite"), f.0.join("away.sqlite"));
    {
        let db = Db::new(&other);
        db.exec("PRAGMA journal_mode=WAL;");
        db.exec(SCHEMA);
        db.exec(AUTH);
        // The same runs, or the change in them would have the chat looked at again anyway.
        db.exec("INSERT INTO orchestration_v2_projection_runs VALUES('a','completed','2027-01-01T00:00:00Z',1),('b','completed','2027-01-01T00:00:00Z',1);");
        db.exec(r#"INSERT INTO orchestration_v2_projection_provider_sessions VALUES('b','{"cwd":"C:/Sandbox/Life/Top"}');"#);
    }
    // T3 has closed the old ones, so Windows lets them be moved.
    drop(db);
    let mut todo = true;
    let (got, b) = read_between(&f, Some(&old), move |_| if std::mem::take(&mut todo) {
        fs::rename(&path, &away).unwrap();
        fs::rename(&other, &path).unwrap();
    });
    assert!(got.unwrap().is_err() || called(&b, "b").as_deref() == Some("Private chat"), "its name shows: {:?}", called(&b, "b"));
    let (got, b) = read_between(&f, Some(&old), |_| ());
    got.unwrap().unwrap();
    assert_eq!(called(&b, "b").as_deref(), Some("Private chat"));
}

/// T3 can fill in a checkpoint after a later one. And the only sign of a deleted chat can be a checkpoint: its helper is still there.
#[test]
fn privacy_a_checkpoint_counts_when_its_late_or_its_chat_is_gone() {
    let table = "orchestration_v2_projection_checkpoints";
    let files = |path: &str| json!({"files": [{"path": path, "kind": "modified"}]});
    let when = "2027-01-01T00:04:00Z";
    for was in ["missing", "error"] {
        let (f, db, _fake) = setup();
        db.exec(&format!("UPDATE projection_projects SET workspace_root='{}';", f.0.to_string_lossy().replace('\\', "/")));
        db.exec(&format!("INSERT INTO {table} VALUES('b','{was}','{when}','{{\"files\":[]}}'),('b','ready','{when}','{}');", files("src/b.rs")));
        let mut c = f.collector();
        assert_eq!(get(&c.refresh().unwrap(), "chat:demo:b").name, "Beta chat");
        db.exec(&format!("INSERT INTO {table} VALUES('b','ready','{when}','{}');", files("src/c.rs")));
        c.cache.get_mut("t3").unwrap().source.checked = 0;
        assert_eq!(get(&c.refresh().unwrap(), "chat:demo:b").name, "Beta chat");
        db.exec(&format!("UPDATE {table} SET status='ready',payload_json='{}' WHERE status='{was}';", files("Life/Top/letter.md")));
        c.cache.get_mut("t3").unwrap().source.checked = 0;
        assert_eq!(get(&c.refresh().unwrap(), "chat:demo:b").name, "Private chat", "{was}");
    }
    let (f, db, _fake) = setup();
    db.exec(&format!("UPDATE projection_projects SET workspace_root='{}';", f.0.to_string_lossy().replace('\\', "/")));
    // One deleted, and one rolled back, which T3 calls stale. Neither puts a file on the map.
    db.exec(&format!("INSERT INTO {table} VALUES('a','ready','{when}','{}'),('a','ready','{when}','{}'),('b','stale','{when}','{}'),('b','stale','{when}','{}');
        UPDATE orchestration_v2_projection_threads SET deleted_at='{when}' WHERE thread_id='a';", files("Life/Top/letter.md"), files("src/gone.rs"), files("Life/Top/letter.md"), files("src/stale.rs")));
    let m = f.collector().refresh().unwrap();
    assert_eq!(["b", "c"].map(|id| get(&m, &format!("chat:demo:{id}")).name.as_str()), ["Private chat"; 2]);
    let text = serde_json::to_string(&m).unwrap();
    for name in ["letter.md", "gone.rs", "stale.rs"] { assert!(!text.contains(name), "{name}") }
}

/// T3 rewrites a session where it stands when it goes to another folder, or to another chat.
#[test]
fn privacy_a_session_changed_in_place_is_seen() {
    let (f, db) = logged();
    let run = |sql: &str| db.lock().unwrap().exec(sql);
    let table = "orchestration_v2_projection_provider_sessions";
    let read = |old: Option<&Batch>| { let (got, b) = read_between(&f, old, |_| ()); got.unwrap().unwrap(); b };
    let hidden = |b: &Batch| ["a", "b", "c"].into_iter().filter(|id| called(b, id).as_deref() == Some("Private chat")).collect::<String>();
    run(&format!(r#"INSERT INTO {table} VALUES('a','{{"cwd":"D:/work","updatedAt":"2027-01-01T00:01:00Z"}}'),('b','{{"cwd":"D:/work","updatedAt":"2027-01-01T00:01:00Z"}}');"#));
    let first = read(None);
    assert_eq!(hidden(&first), "");
    run(&format!(r#"UPDATE {table} SET payload_json='{{"cwd":"C:/Sandbox/Life/Top","updatedAt":"2027-01-01T00:02:00Z"}}' WHERE thread_id='a';"#));
    let moved = read(Some(&first));
    run(&format!(r#"UPDATE {table} SET thread_id='b',payload_json='{{"cwd":"C:/Sandbox/Life/Top","updatedAt":"2027-01-01T00:03:00Z"}}' WHERE thread_id='a';"#));
    let handed = read(Some(&moved));
    assert_eq!([hidden(&moved), hidden(&handed)], ["ac", "abc"], "in another folder, and then in another chat");
}

/// Whatever crashes while a map is shown, the ones after it still get there.
#[test]
fn a_crash_while_a_map_is_shown_does_not_stop_the_next_one() {
    let (f, _db, fake) = setup();
    let mut c = f.collector();
    at(&fake, 1500, |k| k.0.out.lock().unwrap().push(json!({"_tag":"Chunk","requestId":"1","values":[]})));
    let (mut calls, mut shown) = (0, 0);
    let got = c.watch(sec(6), |_| {
        calls += 1;
        if calls == 1 { panic!("made to crash here") }
        shown += 1;
        Ok(())
    });
    assert!(got.is_ok(), "{:?}", got.err());
    assert!(shown > 0, "{calls} calls");
    let log = fs::read_to_string(f.0.join("AppData/Local/Rocker Map/log.txt")).unwrap();
    assert_eq!(log.matches("Showing a map crashed").count(), 1);
    // A check that fails in there still ends its test.
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.collector().watch(Duration::ZERO, |_| panic!("a failed check"))));
    assert!(failed.unwrap().is_err());
}

/// The reader crashes while T3's records are locked, and the next one can't read them either.
#[test]
fn a_reader_that_crashes_while_t3_is_locked_keeps_the_names() {
  // Beside T3's read, in the middle of it, and after it.
  let places: [fn(&mut Collector); 3] = [|c| c.queue = |_| panic!("made to crash here"), |c| c.start = || panic!("made to crash here"), |c| c.space = |_| panic!("made to crash here")];
  for (n, crash) in places.into_iter().enumerate() {
    let (f, db, _fake) = setup();
    let mut c = f.collector();
    let names = |m: &Map| ["a", "b"].map(|id| m.things.iter().find(|t| t.id == format!("chat:demo:{id}")).map(|t| t.name.clone()));
    let right = ["Alpha chat", "Beta chat"].map(|s| Some(s.to_owned()));
    assert_eq!(names(&c.refresh().unwrap()), right);
    db.exec("BEGIN EXCLUSIVE;");
    let again = |mut c: Collector| {
        for (k, was) in &mut c.cache { if ["t3", "jobs", "space", "codex", "claude"].contains(&k.as_str()) { (was.source.checked, was.source.time) = (0, 0) } }
        c.collect(false, true).unwrap()
    };
    crash(&mut c);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| again(c))).is_err(), "{n}");
    assert!(SPARE.lock().unwrap()[&f.0].values().all(|c| c.data.reader.is_none()), "T3's database is still open, {n}");
    let mut next = f.collector().resumed();
    assert_eq!(names(&again(next)), right, "{n}");
    // Only once.
    assert_eq!(names(&again(f.collector().resumed())), [None, None], "{n}");
    // The settings change before the next one starts. Nobody can tell who's private now, so there are no names.
    next = f.collector();
    db.exec("COMMIT;");
    assert_eq!(names(&next.refresh().unwrap()), right, "{n}");
    db.exec("BEGIN EXCLUSIVE;");
    crash(&mut next);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| again(next))).is_err(), "{n}");
    let rules = t3::settings(&f.0);
    let mut text: Value = serde_json::from_slice(&fs::read(&rules).unwrap_or_else(|_| b"{}".to_vec())).unwrap();
    text["changed"] = json!(true);
    fs::write(&rules, text.to_string()).unwrap();
    assert_eq!(names(&again(f.collector().resumed())), [None, None], "{n}");
    db.exec("COMMIT;");
  }
}

/// T3 comes back and drops again, over and over, while a whole read takes seconds. The reads don't follow each other.
#[test]
fn slow_whole_reads_rest_while_t3_keeps_dropping_out() {
    thread_local! { static HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    HERE.set(true);
    let (f, _db, fake) = setup();
    fake.0.drop.store(true, Ordering::SeqCst);
    let mut c = f.collector();
    // T3's records are read on another thread, and only they are slow.
    c.start = || { if !HERE.get() { std::thread::sleep(Duration::from_millis(2500)) } Ok(Some(1798761600000)) };
    feed::WHOLE.take();
    let mut lost = 0;
    let s = c.watch(sec(24), |m| { lost += (shell_of(m) != "ok") as u32; Ok(()) }).unwrap();
    let reads = feed::WHOLE.take();
    println!("{} feeds, whole reads at {:?}", s.feeds, reads.iter().map(|r| (r.0 - reads[0].0, r.1 - r.0)).collect::<Vec<_>>());
    assert!(s.feeds >= 2 && reads.len() >= 3 && lost >= 2, "{} feeds, {} reads, {lost} lost", s.feeds, reads.len());
    // The first one is before the feed ever dropped.
    for w in reads[1..].windows(2) {
        assert!(w[1].0 - w[0].1 >= (w[0].1 - w[0].0) * 5 / 2, "{:?} after one of {:?}", w[1].0 - w[0].1, w[0].1 - w[0].0);
    }
}

/// The live part crashes while T3 is open and has nothing to say. The reader has to get to its restart all the same.
#[test]
fn a_crash_in_the_live_part_hangs_up_on_t3() {
    let (f, _db, fake) = setup();
    let mut c = f.collector();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        static TURNS: AtomicU64 = AtomicU64::new(0);
        feed::LIVE.set(Some(|| if TURNS.fetch_add(1, Ordering::SeqCst) == 3 { panic!("made to crash here") }));
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.watch(sec(60), |_| Ok(())).map(|_| ())));
        let _ = tx.send(got.is_err());
    });
    assert_eq!(rx.recv_timeout(sec(8)), Ok(true), "still waiting for T3's next word");
    assert_eq!(fake.0.subs.load(Ordering::SeqCst), 1);
}

/// `cargo test --release -p collect cost_of_edits -- --ignored --nocapture --test-threads 1` says what the edits cost the first read.
#[test]
#[ignore = "a measurement, not a check"]
fn cost_of_edits_on_the_first_read() {
    // As many edits as in a large fixture: 9,545, of which 7,821 with a list and 896 with several files.
    for diff in [0, 2_000, 20_000] {
        let (f, db, _fake) = setup();
        db.exec(&format!(r#"CREATE INDEX by_chat ON orchestration_v2_projection_turn_items(thread_id,type);
          WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<9545), t(d) AS (SELECT replace(hex(zeroblob({diff}/2)),'0','x'))
          INSERT INTO orchestration_v2_projection_turn_items SELECT 'a','file_change','completed',
           CASE WHEN i>7821 THEN json_object('fileName','D:/work/a.rs','diffStr',d)
            WHEN i>896 THEN json_object('fileName','D:/work/a.rs','changes',json_array(json_object('path','D:/work/a.rs','diff',d)))
            ELSE json_object('fileName','D:/work/a.rs','changes',json_array(json_object('path','D:/work/a.rs','diff',d),json_object('path','D:/work/b.rs'),json_object('path','D:/work/c.rs'))) END FROM n,t;"#));
        let mut ms: Vec<(f64, f64)> = (0..9).map(|_| {
            let (mut b, cpu, t) = (Batch::at("t3", now()), usage().unwrap().2, Instant::now());
            t3::read(&mut b, &f.0.join(".t3/userdata/statev2.sqlite"), &f.0, &Default::default(), None, Default::default()).unwrap();
            ((usage().unwrap().2 - cpu) * 1e3, t.elapsed().as_secs_f64() * 1e3)
        }).collect();
        ms.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!("first read, 9,545 edits, {diff:>6} characters of text each: processor {:>4.0} ms, {:>4.0} at best; clock {:>4.0}", ms[4].0, ms[0].0, ms[4].1);
    }
}

/// One read of T3's records on this thread, with something done just before each of its queries.
fn read_between(f: &Fixture, old: Option<&Batch>, each: impl FnMut(&std::ffi::CStr) + 'static) -> (std::thread::Result<Result<(), String>>, Batch) {
    let mut b = Batch::at("t3", now());
    rocker::BEFORE.set(Some(Box::new(each)));
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t3::read(&mut b, &f.0.join(".t3/userdata/statev2.sqlite"), &f.0, &Default::default(), None, old.map(t3::History::from).unwrap_or_default())));
    rocker::BEFORE.set(None);
    (got, b)
}
fn called(b: &Batch, id: &str) -> Option<String> { b.things.iter().find(|t| t.id == format!("chat:demo:{id}")).map(|t| t.name.clone()) }
/// T3's own way to keep its records: what it writes goes to a log, and a reader never holds it up.
fn logged() -> (Fixture, Arc<Mutex<Db>>) {
    let f = Fixture::new();
    let db = Db::new(&f.0.join(".t3/userdata/statev2.sqlite"));
    db.exec("PRAGMA journal_mode=WAL;");
    db.exec(SCHEMA);
    db.exec(AUTH);
    db.exec("INSERT INTO orchestration_v2_projection_runs VALUES('a','completed','2027-01-01T00:00:00Z',1),('b','completed','2027-01-01T00:00:00Z',1);");
    (f, Arc::new(Mutex::new(db)))
}
/// T3 writes just before one of a read's queries, for each of them in turn. The read after that one must know what was written.
#[test]
fn privacy_a_write_between_two_queries_is_seen_by_the_next_read() {
    let session = r#"INSERT INTO orchestration_v2_projection_provider_sessions VALUES('b','{"cwd":"C:/Sandbox/Life/Top"}');"#;
    let scope = r#"INSERT INTO orchestration_v2_projection_checkpoint_scopes VALUES('b','{"cwd":"C:/Sandbox/Life/Top"}');"#;
    // A helper is private because of the chat over it, and that one is deleted.
    let gone = "UPDATE orchestration_v2_projection_threads SET deleted_at='2027-01-01T00:02:00Z',updated_at='2027-01-01T00:02:00Z' WHERE thread_id='a';";
    let secret = r#"INSERT INTO orchestration_v2_projection_provider_sessions VALUES('a','{"cwd":"C:/Sandbox/Life/Top"}');"#;
    let (mut missed, mut queries) = (vec![], 0);
    for first in [false, true] {
        for (what, before, during, who) in [("a session in Life", "", session, "b"), ("a folder in Life", "", scope, "b"), ("a private chat deleted", secret, gone, "c")] {
            for at in 0..9 {
                let (f, db) = logged();
                if !before.is_empty() { db.lock().unwrap().exec(before) }
                let old = (!first).then(|| { let (got, b) = read_between(&f, None, |_| ()); got.unwrap().unwrap(); b });
                let (n, d) = (std::rc::Rc::new(std::cell::Cell::new(0)), db.clone());
                let count = n.clone();
                let (got, b) = read_between(&f, old.as_ref(), move |_| {
                    if count.get() == at { d.lock().unwrap().exec(during) }
                    count.set(count.get() + 1);
                });
                got.unwrap().unwrap();
                queries = queries.max(n.get());
                if n.get() <= at { break }
                let (got, b) = read_between(&f, Some(&b), |_| ());
                got.unwrap().unwrap();
                if called(&b, who).as_deref() != Some("Private chat") { missed.push(format!("{what}, before query {at} of a {} read", if first { "first" } else { "later" })) }
            }
        }
    }
    assert!(queries >= 3, "{queries}");
    assert!(missed.is_empty(), "never seen:\n{}", missed.join("\n"));
}
/// However a read ends, T3 can write all through it, and its log can be emptied right after. The connection stays open after a
/// whole read, and is closed after one that failed or crashed.
#[test]
fn a_read_never_holds_up_t3_or_its_log() {
    let empty = |f: &Fixture| rocker::rows_to_write(&f.0.join(".t3/userdata/statev2.sqlite"), c"PRAGMA wal_checkpoint(TRUNCATE)");
    let done = vec![vec![Some("0".to_owned()), Some("0".to_owned()), Some("0".to_owned())]];
    let log = |f: &Fixture| fs::metadata(f.0.join(".t3/userdata/statev2.sqlite-wal")).unwrap().len();
    for how in ["whole", "failed", "crashed"] {
        for first in [false, true] {
            let (f, db) = logged();
            let old = (!first).then(|| { let (got, b) = read_between(&f, None, |_| ()); got.unwrap().unwrap(); b });
            if how == "failed" { db.lock().unwrap().exec("INSERT INTO orchestration_v2_projection_runs VALUES('not an ID','completed','2027-01-01T00:00:00Z',1);") }
            let (d, mut n, at) = (db.clone(), 0, if first { 4 } else { 3 });
            let slowest = Arc::new(Mutex::new(Duration::ZERO));
            let took = slowest.clone();
            let (got, b) = read_between(&f, old.as_ref(), move |_| {
                let t = Instant::now();
                d.lock().unwrap().exec("INSERT INTO orchestration_v2_projection_messages VALUES('{}','a','assistant','2027-01-01T00:03:00Z');");
                { let mut most = took.lock().unwrap(); *most = most.max(t.elapsed()); }
                n += 1;
                assert!(how != "crashed" || n <= at, "made to crash here");
            });
            match how {
                "whole" => assert!(got.unwrap().is_ok() && b.reader.is_some()),
                "failed" => assert!(got.unwrap().is_err() && b.reader.is_none()),
                _ => assert!(got.is_err() && b.reader.is_none()),
            }
            assert!(log(&f) > 0);
            assert_eq!(empty(&f).unwrap(), done, "{how}, first {first}: something still reads the log");
            assert_eq!(log(&f), 0);
            println!("{how}, first read {first}: T3's slowest write beside it took {:?}", slowest.lock().unwrap());
        }
    }
}

/// A chat that writes a file under Life is private with its helpers, wherever it runs. One that only talks about Life isn't.
#[test]
fn r14_writing_under_life_is_private() {
    let (f, db, _fake) = setup();
    let home = f.0.to_string_lossy().replace('\\', "\\\\");
    let write = |chat: &str, path: &str| db.exec(&format!("INSERT INTO orchestration_v2_projection_turn_items VALUES('{chat}','file_change','completed','{{\"fileName\":\"{path}\",\"diffStr\":\"{home}\\\\Life\\\\notes.md\"}}');"));
    let names = |m: &Map| ["a", "b", "c"].map(|id| get(m, &format!("chat:demo:{id}")).name.clone());
    write("b", &format!("{home}\\\\Projects\\\\alpha\\\\life\\\\cell.rs"));
    write("b", &format!("{home}\\\\Life\\\\Open-Docs\\\\plan.md"));
    let mut c = f.collector();
    assert_eq!(names(&c.refresh().unwrap()), ["Alpha chat", "Beta chat", "Helper of A"]);
    write("a", &format!("{home}\\\\Life\\\\Top\\\\letter.md"));
    let hidden = ["Private chat", "Beta chat", "Private chat"];
    c.cache.get_mut("t3").unwrap().source.checked = 0;
    assert_eq!(names(&c.refresh().unwrap()), hidden, "same run");
    assert_eq!(names(&f.collector().refresh().unwrap()), hidden, "map opened again");
}


#[test]
fn t3_returns_after_a_start_without_records() {
    let f = Fixture::new();
    let _library = f.library();
    // Publish the complete invented database in one step. Preparing its
    // schema concurrently with the reader would exercise a different fault.
    let prepared = f.0.join("ready.sqlite");
    {
        let db = Db::new(&prepared);
        db.exec(SCHEMA);
        db.exec(AUTH);
    }
    let mut collector = f.collector();
    let mut log = vec![];
    let mut fake = None;
    collector.watch(sec(8), |m| {
        assert_eq!(doubles(m), 0);
        assert!(m.things.iter().any(|t| t.id == "report:1"));
        let live = shell_of(m) == "ok";
        if log.last() != Some(&live) { log.push(live); }
        if fake.is_none() {
            assert!(!live);
            fs::rename(&prepared, f.0.join(".t3/userdata/statev2.sqlite")).unwrap();
            fake = Some(Fake::start(&f, json!([row("a"), row("b"), row("c")])));
        }
        if live {
            assert_eq!(get(m, "chat:demo:a").name, "Alpha chat");
        }
        Ok(())
    }).unwrap();
    assert_eq!(log, [false,true]);
}

/// A shell patch must not republish the previous SQL names once policy changes.
#[test]
fn privacy_live_patch_during_a_locked_read() {
    let (f, db, fake) = setup();
    let mut sent = false;
    let mut cleared = false;
    let mut restored = false;
    let mut c = f.collector();
    let ask = c.ask.clone();
    c.watch(sec(18), |m| {
        let alpha = m.things.iter().any(|t| t.name == "Alpha chat");
        if !sent && m.sources["shell"].status == "ok" && alpha {
            sent = true;
            db.exec("BEGIN EXCLUSIVE;UPDATE orchestration_v2_projection_threads SET title='Changed';");
            f.put("Projects/pc-map/.cache/privacy.json",r#"{"prefixes":["Alpha"],"keep":[]}"#);
            ask.now();
            fake.patch("a", json!({"status":"running"}));
        } else if sent {
            assert!(!alpha && !m.things.iter().any(|t| t.name == "Helper of A"),"stale name from shell");
            if !cleared && m.sources["t3"].status == "unknown" {
                cleared = true;
                db.exec("ROLLBACK;");
                ask.now();
            } else if cleared && m.things.iter().any(|t| t.name == "Beta chat") {
                restored = true;
            }
        }
        Ok(())
    }).unwrap();
    assert!(sent && cleared && restored,"patch={sent} cleared={cleared} recovered={restored}");
}

/// T3 is busy with changes that can wait, and he hides a topic. The name goes as fast as it did when every change was shown.
#[test]
fn privacy_a_hidden_name_goes_at_once_while_changes_are_gathered() {
    let (f, _db, fake) = setup();
    fake.0.rows.lock().unwrap()[0]["activityRunStatus"] = json!("preparing");
    let there = Arc::new(AtomicBool::new(false));
    let over = Arc::new(AtomicBool::new(false));
    let rules = f.0.join("Projects/pc-map/.cache/privacy.json");
    let (k, stop) = (fake.clone(), over.clone());
    std::thread::spawn(move || for i in 0.. {
        if stop.load(Ordering::SeqCst) { return }
        let now = ["starting", "preparing"][i % 2]; k.patch("a", json!({"activityRunStatus": now}));
        std::thread::sleep(Duration::from_millis(100));
    });
    let (seen, stop) = (there.clone(), over.clone());
    let hide = std::thread::spawn(move || {
        let put = |s: &str| { let new = rules.with_extension("new"); fs::write(&new, s).unwrap(); fs::rename(&new, &rules).unwrap() };
        let until = |is: bool| { while seen.load(Ordering::SeqCst) != is && !stop.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(5)) } };
        let mut took = vec![];
        for i in 0..7 {
            until(true);
            std::thread::sleep(Duration::from_millis(400 + 170 * i));
            put(r#"{"prefixes":["Alpha"],"keep":[]}"#);
            let t = Instant::now();
            until(false);
            if stop.load(Ordering::SeqCst) { break }
            took.push(t.elapsed().as_millis());
            put(r#"{"prefixes":[],"keep":[]}"#);
        }
        took
    });
    let (t, mut log) = (Instant::now(), vec![]);
    f.collector().watch(sec(18), |m| {
        note(&mut log, t, format!("{} shell {} t3 {} {:?}", m.things.iter().filter(|t| t.name == "Alpha chat").count(), m.sources["shell"].status, m.sources["t3"].status, m.sources["shell"].reason.as_ref().or(m.sources["t3"].reason.as_ref())));
        there.store(serde_json::to_string(m).unwrap().contains("Alpha chat"), Ordering::SeqCst);
        Ok(())
    }).unwrap();
    over.store(true, Ordering::SeqCst);
    let mut took = hide.join().unwrap();
    took.sort();
    println!("a hidden name was gone after {took:?} ms");
    assert!(took.len() >= 5 && took[took.len() / 2] < 700, "{took:?} {log:#?}");
}
