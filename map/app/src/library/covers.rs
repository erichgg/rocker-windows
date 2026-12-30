//! Only the pictures visible in the current Library. No filesystem calls from row_data.
use super::{data, page};
use slint::{Image, Model, ModelNotify, ModelTracker, SharedPixelBuffer};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::os::windows::{fs::{MetadataExt,OpenOptionsExt},io::AsRawHandle};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc,atomic::{AtomicU32,Ordering::Relaxed},mpsc::{sync_channel,SyncSender}};
use std::time::{Duration,Instant};

const REPORT: u64 = 900_000;
const IMAGE: u64 = 12 << 20;
const PIXELS: u64 = 24_000_000;
const CACHE: usize = 24 << 20;
const WAIT: Duration = Duration::from_millis(1200);
const JOBS: usize = 32;
type Pixels=(Vec<u8>,u32,u32);

#[link(name="kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(root:*const u16)->u32;
    fn GetFinalPathNameByHandleW(file:*mut std::ffi::c_void, path:*mut u16, len:u32, flags:u32)->u32;
    fn CancelSynchronousIo(thread:*mut std::ffi::c_void)->i32;
}

// Reject redirected, offline, and non-local names before opening them. Check the actual handle too.
pub(super) fn local_path(p:&Path,end:Instant)->Option<PathBuf> {
    let name=p.to_str()?.replace('/',"\\");
    let bytes=name.as_bytes();
    if bytes.len()<4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3]!=b":\\" || name[3..].contains(':') || Instant::now()>=end {return None}
    let drive=[bytes[0] as u16,58,92,0];
    // SAFETY: NUL-terminated drive root.
    if unsafe {GetDriveTypeW(drive.as_ptr())}!=3 {return None}
    const UNSAFE:u32=0x400 | 0x1000 | 0x40000 | 0x400000;
    let mut path=PathBuf::from(&name[..3]);
    for part in name[3..].split('\\') {
        if part.is_empty() || part.ends_with([' ','.']) || Instant::now()>=end {return None}
        path.push(part);
        if std::fs::symlink_metadata(&path).ok()?.file_attributes() & UNSAFE != 0 {return None}
    }
    Some(path)
}
fn local_file(p:&Path,end:Instant)->Option<std::fs::File> {
    let path=local_path(p,end)?;
    let name=path.to_str()?;
    let f=std::fs::File::options().read(true).custom_flags(0x00200000).open(&path).ok()?;
    let m=f.metadata().ok()?;
    const UNSAFE:u32=0x400 | 0x1000 | 0x40000 | 0x400000;
    if !m.is_file() || m.file_attributes() & UNSAFE != 0 || data::local() && m.file_attributes() & 0x6 != 0 {return None}
    let mut final_name=vec![0u16;32768];
    // SAFETY: f remains open and final_name owns the stated number of UTF-16 units.
    let n=unsafe {GetFinalPathNameByHandleW(f.as_raw_handle(),final_name.as_mut_ptr(),final_name.len() as u32,0)} as usize;
    if n==0 || n>=final_name.len() {return None}
    let final_name=String::from_utf16(&final_name[..n]).ok()?;
    (final_name.strip_prefix("\\\\?\\")?.to_lowercase()==name.to_lowercase()).then_some(f)
}

pub(super) fn bytes(p:&Path,limit:u64,end:Instant)->Option<Vec<u8>> {
    let mut file=local_file(p,end)?;
    let meta=file.metadata().ok()?;
    let n=meta.len();
    if n==0 || n>limit {return None}
    let mut v=vec![0;n as usize];
    for chunk in v.chunks_mut(65536) {
        if Instant::now()>=end {return None}
        file.read_exact(chunk).ok()?;
    }
    let after=file.metadata().ok()?;
    (Instant::now()<end && n==after.len() && meta.modified().ok()?==after.modified().ok()?).then_some(v)
}

pub(super) fn allowed(w:u32,h:u32)->bool { w!=0 && h!=0 && u64::from(w)*u64::from(h)<=PIXELS }

fn decode(buf:&[u8],size:(u32,u32))->Option<Pixels> {
    use windows::Win32::{Graphics::Imaging::*,System::Com::*};
    // SAFETY: COM was initialized by the worker. The stream and all its consumers drop before buf.
    unsafe {
        let factory:IWICImagingFactory=CoCreateInstance(&CLSID_WICImagingFactory,None,CLSCTX_INPROC_SERVER).ok()?;
        let stream=factory.CreateStream().ok()?;
        stream.InitializeFromMemory(buf).ok()?;
        let decoder=factory.CreateDecoderFromStream(&stream,std::ptr::null(),WICDecodeMetadataCacheOnDemand).ok()?;
        let frame=decoder.GetFrame(0).ok()?;
        let (mut w,mut h)=(0,0);
        frame.GetSize(&mut w,&mut h).ok()?;
        if !allowed(w,h) {return None}
        let k=(size.0 as f64/w as f64).min(size.1 as f64/h as f64).min(1.);
        let (w,h)=((w as f64*k).ceil() as u32,(h as f64*k).ceil() as u32);
        let scaler=factory.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame,w,h,WICBitmapInterpolationModeFant).ok()?;
        let converter=factory.CreateFormatConverter().ok()?;
        converter.Initialize(&scaler,&GUID_WICPixelFormat32bppRGBA,WICBitmapDitherTypeNone,None,0.,WICBitmapPaletteTypeCustom).ok()?;
        let mut v=vec![0;(w*h*4) as usize];
        converter.CopyPixels(std::ptr::null(),w*4,&mut v).ok()?;
        Some((v,w,h))
    }
}

pub(super) fn approved(p:&Path,size:(u32,u32),end:Instant)->Option<Pixels> {
    if data::local() && !data::local_image(p) {return None}
    let buffer=bytes(p,IMAGE,end)?;
    let hash=data::digest(&buffer)?;
    if !data::approved(&hash) || Instant::now()>=end {return None}
    let image=decode(&buffer,size)?;
    (Instant::now()<end && data::approved(&hash)).then_some(image)
}

fn eligible(p:&data::Piece)->bool {
    p.pictures>0 && p.sha.len()==64 && !p.aside && super::linkable(p)
}

pub(super) fn first(p:&data::Piece,end:Instant)->Option<PathBuf> {
    if !eligible(p) {return None}
    let file=Path::new(&p.path);
    let report=bytes(file,REPORT,end)?;
    if !data::digest(&report)?.eq_ignore_ascii_case(&p.sha) {return None}
    page::first_image(file,&report)
}

// Average the verified pixels on the worker. A tiny diagram's fine lines
// can fall entirely between samples when the renderer scales it directly.
fn thumbnail((rgba, w, h): &Pixels) -> Pixels {
    let scale = (42. / *w as f64).min(20. / *h as f64).min(1.);
    let cols = (*w as f64 * scale).round().max(1.) as u32;
    let rows = (*h as f64 * scale).round().max(1.) as u32;
    let mut out = Vec::with_capacity((cols * rows * 4) as usize);
    for y in 0..rows {
        for x in 0..cols {
            let (mut rgb, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
            for sy in y * h / rows..(y + 1) * h / rows {
                for sx in x * w / cols..(x + 1) * w / cols {
                    let at = ((sy * w + sx) * 4) as usize;
                    let a = u64::from(rgba[at + 3]);
                    for c in 0..3 { rgb[c] += u64::from(rgba[at + c]) * a; }
                    alpha += a;
                    count += 1;
                }
            }
            out.extend(rgb.map(|v| ((v + alpha/2) / alpha.max(1)) as u8));
            out.push(((alpha + count/2) / count) as u8);
        }
    }
    (out, cols, rows)
}

#[test]
fn thumbnails_average_fine_lines_and_ignore_clear_pixels() {
    let mut pixels = [0,0,0,255, 255,255,255,255].repeat(42);
    pixels[..8].copy_from_slice(&[255,0,0,0, 0,255,0,255]);
    let (out,w,h) = thumbnail(&(pixels,84,1));
    assert_eq!((w,h),(42,1));
    assert_eq!(&out[..8], &[0,255,0,128,128,128,128,255]);
}

struct Request { generation:u32, index:usize, books:Arc<data::Books>, stamp:data::Stamp, end:Instant }

pub(super) struct Covers {
    ask:SyncSender<Request>,
    generation:Arc<AtomicU32>,
    source:RefCell<Option<(Arc<data::Books>, data::Stamp)>>,
    pending:RefCell<HashSet<usize>>,
    refused:RefCell<HashSet<usize>>,
    kept:RefCell<VecDeque<(usize,Image,Image,usize)>>,
    revision:Cell<u64>,
    missed:Cell<bool>,
    notify:ModelNotify,
}

impl Covers {
    pub fn new(ui:slint::Weak<crate::Main>)->Rc<Self> {
        let generation=Arc::new(AtomicU32::new(0));
        let live=generation.clone();
        let (ask,requests)=sync_channel::<Request>(JOBS);
        let (arm,watch)=std::sync::mpsc::channel::<Option<Instant>>();
        let worker=std::thread::spawn(move || {
            crate::pictures::begin();
            for job in requests {
                let Request{generation,index,books,stamp,end}=job;
                if generation!=live.load(Relaxed) {
                    let _=ui.upgrade_in_event_loop(move |_| if let Some(lib)=super::library() {
                        let covers=lib.borrow().covers.clone();
                        if covers.missed.replace(false) { covers.notify.reset() }
                    });
                    continue
                }
                let revision=data::revision();
                let _=arm.send(Some(end));
                let fresh=||generation==live.load(Relaxed) && Instant::now()<end && !data::closed() && data::stamp()==Some(stamp);
                let got=fresh().then(||first(&books.pieces[index],end)).flatten()
                    .and_then(|p|approved(&p,(800,500),end))
                    .map(|full| { let small=thumbnail(&full); (full,small) }).filter(|_|fresh());
                let _=arm.send(None);
                let _=ui.upgrade_in_event_loop(move |ui| {
                    use slint::ComponentHandle;
                    let Some(lib)=super::library() else {return};
                    let covers=lib.borrow().covers.clone();
                    if generation!=covers.generation.load(Relaxed) {return}
                    // The deadline is for file I/O and decoding. The UI may still be drawing its first frame.
                    // Accept a completed buffer only under the same approvals and Library generation.
                    covers.arrive(index,got.filter(|_|data::revision()==revision));
                    ui.window().request_redraw();
                });
            }
        });
        // One deadline watcher per Library. Never create a new worker to get around a slow read.
        std::thread::spawn(move || {
            while let Ok(signal)=watch.recv() {
                if let Some(end)=signal {
                    if let Err(std::sync::mpsc::RecvTimeoutError::Timeout)=watch.recv_timeout(end.saturating_duration_since(Instant::now())) {
                        // SAFETY: this thread owns the live join handle. Cancel only this worker's pending I/O.
                        unsafe {CancelSynchronousIo(worker.as_raw_handle());}
                    }
                }
            }
        });
        Rc::new(Self{ask,generation,source:Default::default(),pending:Default::default(),refused:Default::default(),kept:Default::default(),revision:Cell::new(data::revision()),missed:Cell::new(false),notify:Default::default()})
    }

    pub fn reset(&self,source:Option<(Arc<data::Books>,data::Stamp)>) {
        self.revision.set(data::revision());
        self.generation.fetch_add(1,Relaxed);
        self.pending.borrow_mut().clear();
        self.refused.borrow_mut().clear();
        self.kept.borrow_mut().clear();
        self.missed.set(false);
        *self.source.borrow_mut()=source;
        self.notify.reset();
    }

    fn arrive(&self,i:usize,got:Option<(Pixels,Pixels)>) {
        self.pending.borrow_mut().remove(&i);
        if let Some(((v,w,h),(small,sw,sh)))=got {
            let mut kept=self.kept.borrow_mut();
            kept.push_back((i,Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&v,w,h)),
                Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&small,sw,sh)),v.len()+small.len()));
            while kept.iter().map(|e|e.3).sum::<usize>()>CACHE {kept.pop_front();}
            drop(kept);
            self.notify.row_changed(i);
        } else {self.refused.borrow_mut().insert(i);}
        if self.missed.get() && self.pending.borrow().is_empty() {self.missed.set(false);self.notify.reset()}
    }
}

impl Model for Covers {
    type Data=Image;
    fn model_tracker(&self)->&dyn ModelTracker {&self.notify}
    fn row_count(&self)->usize {self.source.borrow().as_ref().map_or(0,|(b,_)|b.pieces.len())}
    fn row_data(&self,i:usize)->Option<Image> {
        let source=self.source.borrow();
        let (b,stamp)=source.as_ref()?;
        let p=b.pieces.get(i)?;
        if self.revision.get()!=data::revision() {return Some(Image::default())}
        if let Some((_,pic,_,_))=self.kept.borrow().iter().find(|e|e.0==i) {return Some(pic.clone())}
        if eligible(p) && !self.refused.borrow().contains(&i) && !self.pending.borrow().contains(&i) {
            let job=Request{generation:self.generation.load(Relaxed),index:i,books:b.clone(),stamp:*stamp,end:Instant::now()+WAIT};
            if self.pending.borrow().len()<JOBS && self.ask.try_send(job).is_ok() {self.pending.borrow_mut().insert(i);}
            else {self.missed.set(true)}
        }
        Some(Image::default())
    }
}

// Share the request, generation, approvals and byte limit with the larger
// cover. Changing the view never opens a file to make another size.
pub(super) struct Thumbnails(pub Rc<Covers>);

impl Model for Thumbnails {
    type Data = Image;
    fn model_tracker(&self) -> &dyn ModelTracker { &self.0.notify }
    fn row_count(&self) -> usize { self.0.row_count() }
    fn row_data(&self, i: usize) -> Option<Image> {
        let image = self.0.row_data(i)?;
        if image.size().width == 0 { return Some(image) }
        self.0.kept.borrow().iter().find(|e| e.0 == i).map(|e| e.2.clone())
    }
}

pub(super) fn preference()->bool {
    std::fs::read(crate::save::folder().join("library-view")).is_ok_and(|v|v==b"pictures")
}
pub(super) fn remember(pictures:bool)->bool {
    let file=crate::save::folder().join("library-view");
    let staging=file.with_extension("part");
    let value=if pictures {"pictures"} else {"list"};
    std::fs::write(&staging,value).is_ok() && std::fs::rename(&staging,&file).is_ok()
}
