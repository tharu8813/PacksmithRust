//! Bounded background thumbnail decoding; GPU uploads stay on the UI thread.
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, mpsc, Arc},
};

const QUEUE: usize = 96;
const CACHE: usize = 512;
const UPLOADS_PER_FRAME: usize = 12;
const MAX_SIDE: u32 = 4096;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const PREFETCH_MARGIN: f32 = 48.0;

// A small overscan prevents placeholders at the edge of a scrolling view.
// Layout and input widgets are still allocated even when no image is needed.
pub(crate) fn near_viewport(clip: egui::Rect, item: egui::Rect) -> bool {
    clip.expand(PREFETCH_MARGIN).intersects(item)
}
pub(crate) fn upcoming_visible(ui: &egui::Ui, size: egui::Vec2) -> bool {
    near_viewport(ui.clip_rect(), egui::Rect::from_min_size(ui.next_widget_position(), size))
}

struct Request { generation: u64, name: String, path: PathBuf }
struct Completed { generation: u64, name: String, image: Option<ColorImage> }
struct Cached { texture: Option<TextureHandle>, last_use: u64 }

fn decode(path: &Path) -> Option<ColorImage> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES { return None; }
    let (w, h) = image::ImageReader::open(path).ok()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE { return None; }
    let rgba = image::ImageReader::open(path).ok()?.decode().ok()?
        .thumbnail(64, 64).to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize], rgba.as_raw(),
    ))
}

pub struct Thumbnails {
    tx: mpsc::SyncSender<Request>,
    rx: mpsc::Receiver<Completed>,
    generation: Arc<AtomicU64>,
    pending: HashSet<String>,
    cache: HashMap<String, Cached>,
    clock: u64,
}

impl Thumbnails {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, requests) = mpsc::sync_channel::<Request>(QUEUE);
        let (results, rx) = mpsc::sync_channel::<Completed>(QUEUE);
        let generation = Arc::new(AtomicU64::new(0));
        let current = Arc::clone(&generation);
        std::thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                if request.generation != current.load(Ordering::Acquire) { ctx.request_repaint(); continue; }
                let image = decode(&request.path);
                if request.generation != current.load(Ordering::Acquire) { ctx.request_repaint(); continue; }
                if results.send(Completed {
                    generation: request.generation, name: request.name, image,
                }).is_err() { break; }
                ctx.request_repaint();
            }
        });
        Self { tx, rx, generation, pending: HashSet::new(), cache: HashMap::new(), clock: 0 }
    }
    pub fn reset(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.pending.clear();
        self.cache.clear();
        self.clock = 0;
    }
    // None: not requested/cached; Some(None): decoding failed (negative cache).
    pub fn cached(&mut self, name: &str) -> Option<Option<TextureHandle>> {
        let value = self.cache.get_mut(name)?;
        self.clock = self.clock.saturating_add(1);
        value.last_use = self.clock;
        Some(value.texture.clone())
    }
    fn insert(&mut self, name: String, texture: Option<TextureHandle>) {
        if self.cache.len() >= CACHE && !self.cache.contains_key(&name) {
            if let Some(old) = self.cache.iter().min_by_key(|(_, v)| v.last_use).map(|(k, _)| k.clone()) {
                self.cache.remove(&old);
            }
        }
        self.clock = self.clock.saturating_add(1);
        self.cache.insert(name, Cached { texture, last_use: self.clock });
    }
    pub fn request(&mut self, name: &str, path: PathBuf) {
        if self.pending.contains(name) || self.cache.contains_key(name) || self.pending.len() >= QUEUE { return; }
        let request = Request { generation: self.generation.load(Ordering::Acquire), name: name.into(), path };
        if self.tx.try_send(request).is_ok() { self.pending.insert(name.into()); }
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        let mut drained = 0;
        for _ in 0..UPLOADS_PER_FRAME {
            let Ok(result) = self.rx.try_recv() else { break; };
            drained += 1;
            if result.generation != self.generation.load(Ordering::Acquire) { continue; }
            self.pending.remove(&result.name);
            let texture = result.image.map(|image|
                ctx.load_texture(&result.name, image, TextureOptions::NEAREST));
            self.insert(result.name, texture);
        }
        // Even a full batch of stale results must schedule another drain:
        // reset cleared pending, but the bounded worker output can still be full.
        if drained == UPLOADS_PER_FRAME { ctx.request_repaint(); }
        if !self.pending.is_empty() { ctx.request_repaint_after(std::time::Duration::from_millis(30)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_preserves_aspect_and_bounds_size() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("wide.png");
        image::RgbaImage::from_pixel(128, 64, image::Rgba([255, 0, 0, 255])).save(&p).unwrap();
        let thumb = decode(&p).unwrap();
        assert_eq!(thumb.size, [64, 32]);
    }
    #[test]
    fn invalid_or_oversized_image_has_no_thumbnail() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("bad.png");
        std::fs::write(&p, b"not a png").unwrap();
        assert!(decode(&p).is_none());
        image::RgbaImage::new(MAX_SIDE + 1, 1).save(&p).unwrap();
        assert!(decode(&p).is_none());
    }
    #[test]
    fn viewport_margin_avoids_far_offscreen_requests() {
        let clip = egui::Rect::from_min_max(egui::pos2(0.,0.),egui::pos2(400.,300.));
        let rect = |y| egui::Rect::from_min_size(egui::pos2(20.,y),egui::vec2(100.,42.));
        assert!(near_viewport(clip,rect(10.)));
        assert!(near_viewport(clip,rect(320.)));
        assert!(near_viewport(clip,rect(-60.)));
        assert!(!near_viewport(clip,rect(360.)));
        assert!(!near_viewport(clip,rect(-100.)));
    }
    #[test]
    fn cache_retains_recently_used_positive_and_negative_entries() {
        let ctx = egui::Context::default();
        let (tx, _requests) = mpsc::sync_channel(QUEUE);
        let (_results, rx) = mpsc::channel();
        let mut thumbnails = Thumbnails {
            tx, rx, generation: Arc::new(AtomicU64::new(0)), pending: HashSet::new(),
            cache: HashMap::new(), clock: 0,
        };
        let texture = ctx.load_texture("hot", ColorImage::new([1,1],egui::Color32::WHITE),TextureOptions::NEAREST);
        thumbnails.insert("hot".into(),Some(texture));
        for i in 1..CACHE { thumbnails.insert(i.to_string(),None); }
        assert!(matches!(thumbnails.cached("hot"),Some(Some(_))));
        assert!(matches!(thumbnails.cached("1"),Some(None)));
        thumbnails.insert("new".into(),None);
        assert_eq!(thumbnails.cache.len(),CACHE);
        assert!(thumbnails.cached("2").is_none());
        assert!(matches!(thumbnails.cached("hot"),Some(Some(_))));
        assert!(matches!(thumbnails.cached("1"),Some(None)));
        thumbnails.reset();
        assert!(thumbnails.cache.is_empty());
    }
    #[test]
    fn reset_rejects_old_generation_results() {
        let ctx = egui::Context::default();
        let (tx, _requests) = mpsc::sync_channel(QUEUE);
        let (results, rx) = mpsc::channel();
        let mut thumbnails = Thumbnails {
            tx, rx, generation: Arc::new(AtomicU64::new(0)), pending: HashSet::new(),
            cache: HashMap::new(), clock: 0,
        };
        thumbnails.reset();
        thumbnails.pending.insert("stone".into());
        results.send(Completed { generation: 0, name: "stone".into(), image: None }).unwrap();
        thumbnails.poll(&ctx);
        assert!(thumbnails.cached("stone").is_none());
        assert!(thumbnails.pending.contains("stone"));
        results.send(Completed { generation: 1, name: "stone".into(), image: None }).unwrap();
        thumbnails.poll(&ctx);
        assert!(matches!(thumbnails.cached("stone"), Some(None)));
        assert!(!thumbnails.pending.contains("stone"));
    }
}
