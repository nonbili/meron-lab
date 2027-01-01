//! Stickers that move. Telegram has two kinds: drawings in Lottie, which a
//! hidden web view makes into pictures that are then played here, and videos
//! without sound, which GTK plays itself. Strangers send them, so the drawings
//! are only ever read in the web view's own process.

use super::str_of;
use base64::Engine;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use webkit::prelude::*;

/// Telegram's are at most 64 KB packed, and a few hundred unpacked.
const LARGEST: u64 = 8 * 1024 * 1024;
/// More than any sticker takes to draw, on a slow computer too.
const LONGEST: Duration = Duration::from_secs(20);
/// How long the web view is kept for the next one.
const IDLE: Duration = Duration::from_secs(30);
/// How many drawn ones are kept, at a few megabytes each at most.
const KEPT: usize = 24;
/// How often to look whether a video is still in view.
const LOOK: Duration = Duration::from_millis(250);

const PLAYER: &str = include_str!("../data/lottie-web/lottie_light_canvas.min.js");
const LICENSE: &str = include_str!("../data/lottie-web/LICENSE.md");

/// Draws `text` into pictures within `width` and `height`, at most 30 a second
/// and six seconds of them.
const DRAW: &str = "
const canvas = document.createElement('canvas');
canvas.width = width;
canvas.height = height;
const animation = lottie.loadAnimation({
  renderer: 'canvas',
  loop: false,
  autoplay: false,
  animationData: JSON.parse(text),
  rendererSettings: {
    context: canvas.getContext('2d'),
    clearCanvas: true,
    preserveAspectRatio: 'xMidYMid meet',
  },
});
const step = Math.max(1, animation.frameRate / 30);
const end = Math.min(animation.totalFrames, 180 * step);
const frames = [];
for (let frame = 0; frame < end; frame += step) {
  animation.goToAndStop(frame, true);
  frames.push(canvas.toDataURL('image/png').split(',')[1]);
}
const rate = animation.frameRate / step;
animation.destroy();
return JSON.stringify({ rate, frames });
";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moving {
    Drawing,
    Video,
}

/// How a sticker moves, if it does.
pub fn moving(media: &Value) -> Option<Moving> {
    if media["kind"] != "sticker" {
        return None;
    }
    match str_of(media, "mime").as_str() {
        // The second is what bridges to Matrix call them.
        "application/x-tgsticker" | "video/lottie+json" => Some(Moving::Drawing),
        "video/webm" | "video/mp4" => Some(Moving::Video),
        _ => None,
    }
}

/// A sticker's pictures, as PNG.
struct Frames {
    rate: f64,
    pictures: Vec<glib::Bytes>,
}

impl Frames {
    fn of(drawn: &str) -> Option<Frames> {
        let drawn: Value = serde_json::from_str(drawn).ok()?;
        let read = |picture: &Value| {
            let bytes = base64::engine::general_purpose::STANDARD.decode(picture.as_str()?);
            Some(glib::Bytes::from_owned(bytes.ok()?))
        };
        let pictures: Option<Vec<_>> = drawn["frames"].as_array()?.iter().map(read).collect();
        let pictures = pictures.filter(|pictures| !pictures.is_empty())?;
        let rate = drawn["rate"].as_f64().filter(|rate| *rate > 0.0)?;
        Some(Frames { rate, pictures })
    }

    fn show(&self, at: usize, on: &gtk::Picture) {
        let texture = self.pictures.get(at).map(gdk::Texture::from_bytes);
        if let Some(Ok(texture)) = texture {
            on.set_paintable(Some(&texture));
        }
    }
}

/// The text of a drawing, which Telegram packs with gzip.
fn text_of(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(LARGEST).read_to_end(&mut bytes).ok()?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let packed = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
        let unpacking = gio::ZlibDecompressor::new(gio::ZlibCompressorFormat::Gzip);
        let unpacked = gio::ConverterInputStream::new(&packed, &unpacking);
        bytes = Vec::new();
        loop {
            let some = unpacked
                .read_bytes(64 * 1024, gio::Cancellable::NONE)
                .ok()?;
            if some.is_empty() {
                break;
            }
            bytes.extend_from_slice(&some);
            if bytes.len() as u64 > LARGEST {
                return None;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

/// The web view that draws, once its page is there.
async fn drawing_view() -> webkit::WebView {
    let web = webkit::WebView::builder()
        .network_session(&webkit::NetworkSession::new_ephemeral())
        .build();
    let (loaded, wait) = async_channel::bounded::<()>(1);
    web.connect_load_changed(move |_, event| {
        if event == webkit::LoadEvent::Finished {
            loaded.close();
        }
    });
    // Nothing is fetched, whatever a sticker names.
    let page = format!(
        "<!DOCTYPE html><!--\n{LICENSE}--><meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'none'; script-src 'unsafe-inline'; img-src data:\">\
         <script>{PLAYER}</script>"
    );
    web.load_html(&page, None);
    let _ = wait.recv().await;
    web
}

type Drawn = ((PathBuf, i32, i32), Rc<Frames>);

pub struct Stickers {
    web: RefCell<Option<webkit::WebView>>,
    /// One is drawn at a time: what ends the web view ends only that one.
    turn: (async_channel::Sender<()>, async_channel::Receiver<()>),
    /// The last ones drawn, newest last.
    drawn: RefCell<Vec<Drawn>>,
    /// How many were asked for, by which the web view is known to be idle.
    asked: Cell<u64>,
}

impl Default for Stickers {
    fn default() -> Self {
        Stickers {
            web: RefCell::default(),
            turn: async_channel::bounded(1),
            drawn: RefCell::default(),
            asked: Cell::default(),
        }
    }
}

impl Stickers {
    fn known(&self, key: &(PathBuf, i32, i32)) -> Option<Rc<Frames>> {
        let mut drawn = self.drawn.borrow_mut();
        let at = drawn.iter().position(|(known, _)| known == key)?;
        let found = drawn.remove(at);
        let frames = found.1.clone();
        drawn.push(found);
        Some(frames)
    }

    /// The pictures of the drawing at `path`, unless it is no longer
    /// `wanted` when its turn comes.
    async fn frames(
        self: &Rc<Self>,
        path: PathBuf,
        (width, height): (i32, i32),
        wanted: impl Fn() -> bool,
    ) -> Option<Rc<Frames>> {
        let key = (path, width, height);
        if let Some(frames) = self.known(&key) {
            return Some(frames);
        }
        self.turn.0.send(()).await.ok()?;
        // The same one may have been drawn while this waited.
        let mut frames = self.known(&key);
        if frames.is_none() && wanted() {
            frames = self.draw(&key).await.map(Rc::new);
            if let Some(frames) = &frames {
                let mut drawn = self.drawn.borrow_mut();
                drawn.push((key, frames.clone()));
                if drawn.len() > KEPT {
                    drawn.remove(0);
                }
            }
        }
        let _ = self.turn.1.try_recv();
        frames
    }

    async fn draw(self: &Rc<Self>, (path, width, height): &(PathBuf, i32, i32)) -> Option<Frames> {
        let path = path.clone();
        let text = gio::spawn_blocking(move || text_of(&path)).await.ok()??;
        let asked = self.asked.get() + 1;
        self.asked.set(asked);
        let drawing = async {
            let known = self.web.borrow().clone();
            let web = match known {
                Some(web) => web,
                None => {
                    let web = drawing_view().await;
                    self.web.replace(Some(web.clone()));
                    web
                }
            };
            let given = glib::VariantDict::new(None);
            given.insert("text", text.replace('\0', ""));
            given.insert("width", f64::from(*width));
            given.insert("height", f64::from(*height));
            web.call_async_javascript_function_future(DRAW, Some(&given.end()), None, None)
                .await
        };
        let drawn = match glib::future_with_timeout(LONGEST, drawing).await {
            Ok(Ok(drawn)) => drawn.to_str().to_string(),
            failed => {
                if let Ok(Err(err)) = failed {
                    eprintln!("meron-gnome: a sticker can't be drawn: {}", err.message());
                }
                // It may still be busy with it, or have crashed.
                if let Some(web) = self.web.take() {
                    web.terminate_web_process();
                }
                return None;
            }
        };
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(IDLE, move || {
            if let Some(this) = this.upgrade().filter(|this| this.asked.get() == asked) {
                this.web.take();
            }
        });
        gio::spawn_blocking(move || Frames::of(&drawn)).await.ok()?
    }
}

/// Whether anyone can see `widget` where it is scrolled to.
fn in_view(widget: &gtk::Picture) -> bool {
    let window = widget.root().and_downcast::<gtk::Window>();
    if window.is_none_or(|window| window.is_suspended()) {
        return false;
    }
    let scroll = widget.ancestor(gtk::ScrolledWindow::static_type());
    let Some(scroll) = scroll else { return true };
    let bounds = widget.compute_bounds(&scroll);
    bounds.is_some_and(|bounds| {
        bounds.y() < scroll.height() as f32 && bounds.y() + bounds.height() > 0.0
    })
}

/// Call `step` with whether `on` is in view, `every` so often while it is
/// shown, and once as it no longer is.
fn keep_up(on: &gtk::Picture, every: Duration, step: impl Fn(&gtk::Picture, bool) + 'static) {
    let step = Rc::new(step);
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let start = {
        let (step, timer) = (step.clone(), timer.clone());
        move |on: &gtk::Picture| {
            let (step, weak) = (step.clone(), on.downgrade());
            let next = glib::timeout_add_local(every, move || {
                if let Some(on) = weak.upgrade() {
                    step(&on, in_view(&on));
                }
                glib::ControlFlow::Continue
            });
            if let Some(old) = timer.replace(Some(next)) {
                old.remove();
            }
        }
    };
    if on.is_mapped() {
        start(on);
    }
    on.connect_map(start);
    on.connect_unmap(move |on| {
        if let Some(timer) = timer.take() {
            timer.remove();
        }
        step(on, false);
    });
}

/// Show the sticker at `path` on `on`, `size` large, moving unless `still`. If
/// it can't be shown, `failed` is called.
pub fn show(
    stickers: &Rc<Stickers>,
    on: &gtk::Picture,
    how: Moving,
    path: PathBuf,
    size: (i32, i32),
    still: Rc<Cell<bool>>,
    failed: impl Fn() + 'static,
) {
    if how == Moving::Video {
        let video = gtk::MediaFile::for_filename(path);
        video.set_muted(true);
        video.set_loop(true);
        video.connect_error_notify(move |video| {
            if video.error().is_some() {
                failed();
            }
        });
        // Without anything to play it with, it has failed already.
        if video.error().is_some() {
            video.notify("error");
            return;
        }
        on.set_paintable(Some(&video));
        // Started even if it is to stay still, for its first picture.
        video.play();
        return keep_up(on, LOOK, move |_, seen| {
            let plays = seen && !still.get();
            if video.is_playing() != plays {
                video.set_playing(plays);
            }
        });
    }
    let (stickers, on) = (stickers.clone(), on.downgrade());
    glib::spawn_future_local(async move {
        let wanted = || on.upgrade().is_some();
        let frames = stickers.frames(path, size, wanted).await;
        let Some(on) = on.upgrade() else { return };
        let Some(frames) = frames else {
            return failed();
        };
        frames.show(0, &on);
        let at = Cell::new(0);
        let every = Duration::from_secs_f64(1.0 / frames.rate.clamp(1.0, 60.0));
        keep_up(&on, every, move |on, seen| {
            if seen && !still.get() && frames.pictures.len() > 1 {
                at.set((at.get() + 1) % frames.pictures.len());
                frames.show(at.get(), on);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_stickers_move() {
        let how = |kind: &str, mime: &str| moving(&json!({ "kind": kind, "mime": mime }));
        assert_eq!(
            how("sticker", "application/x-tgsticker"),
            Some(Moving::Drawing)
        );
        assert_eq!(how("sticker", "video/lottie+json"), Some(Moving::Drawing));
        assert_eq!(how("sticker", "video/webm"), Some(Moving::Video));
        assert_eq!(how("sticker", "image/webp"), None);
        assert_eq!(how("video", "video/webm"), None);
        assert_eq!(how("file", "application/x-tgsticker"), None);
    }

    /// `bytes` as gzip packs them.
    fn packed(bytes: &[u8]) -> Vec<u8> {
        let packing = gio::ZlibCompressor::new(gio::ZlibCompressorFormat::Gzip, -1);
        let bytes = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
        let stream = gio::ConverterInputStream::new(&bytes, &packing);
        let mut all = Vec::new();
        loop {
            let some = stream
                .read_bytes(64 * 1024, gio::Cancellable::NONE)
                .unwrap();
            if some.is_empty() {
                return all;
            }
            all.extend_from_slice(&some);
        }
    }

    #[test]
    fn a_drawing_is_unpacked_within_limits() {
        let path = std::env::temp_dir().join(format!("meron-sticker-{}", std::process::id()));
        let read = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            text_of(&path)
        };
        assert_eq!(read(b"{}"), Some("{}".into()));
        assert_eq!(read(&packed(b"{\"w\":512}")), Some("{\"w\":512}".into()));
        assert_eq!(read(&packed(&vec![b' '; LARGEST as usize + 1])), None);
        assert_eq!(read(&[0x1f, 0x8b, 1, 2, 3]), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(text_of(&path), None);
    }

    #[test]
    fn what_was_drawn_is_read_back() {
        let frames = Frames::of(r#"{"rate":30,"frames":["AAEC","AwQ="]}"#).unwrap();
        assert_eq!(frames.rate, 30.0);
        assert_eq!(frames.pictures.len(), 2);
        assert_eq!(&frames.pictures[0][..], [0, 1, 2]);
        assert!(Frames::of(r#"{"rate":30,"frames":[]}"#).is_none());
        assert!(Frames::of(r#"{"rate":0,"frames":["AAEC"]}"#).is_none());
        assert!(Frames::of("").is_none());
    }

    /// Needs a display, and to run alone:
    /// `cargo test -- --ignored a_sticker_is_drawn`.
    #[test]
    #[ignore = "needs a display"]
    fn a_sticker_is_drawn() {
        gtk::init().unwrap();
        // A red square that moves from the left half to the right.
        let square = json!({
            "v": "5.5.2", "tgs": 1, "fr": 60, "ip": 0, "op": 60, "w": 512, "h": 512,
            "layers": [{
                "ty": 4, "ind": 1, "ip": 0, "op": 60, "st": 0,
                "ks": { "p": { "a": 1, "k": [
                    { "t": 0, "s": [128, 256], "e": [384, 256],
                      "i": { "x": 1, "y": 1 }, "o": { "x": 0, "y": 0 } },
                    { "t": 60 },
                ] } },
                "shapes": [{ "ty": "gr", "it": [
                    { "ty": "rc", "p": { "a": 0, "k": [0, 0] },
                      "s": { "a": 0, "k": [200, 200] }, "r": { "a": 0, "k": 0 } },
                    { "ty": "fl", "c": { "a": 0, "k": [1, 0, 0, 1] },
                      "o": { "a": 0, "k": 100 }, "r": 1 },
                    { "ty": "tr", "p": { "a": 0, "k": [0, 0] }, "a": { "a": 0, "k": [0, 0] },
                      "s": { "a": 0, "k": [100, 100] }, "r": { "a": 0, "k": 0 },
                      "o": { "a": 0, "k": 100 } },
                ] }],
            }],
        });
        let folder = std::env::temp_dir().join(format!("meron-stickers-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (good, bad) = (folder.join("good.tgs"), folder.join("bad.tgs"));
        std::fs::write(&good, packed(square.to_string().as_bytes())).unwrap();
        std::fs::write(&bad, packed(b"{ not a drawing")).unwrap();
        let stickers = Rc::new(Stickers::default());
        let drawn = glib::MainContext::default().block_on(async {
            let size = (160, 160);
            // One that can't be drawn doesn't keep the next from it.
            assert!(stickers.frames(bad, size, || true).await.is_none());
            assert!(
                stickers
                    .frames(good.clone(), size, || false)
                    .await
                    .is_none()
            );
            stickers.frames(good, size, || true).await.unwrap()
        });
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!((drawn.rate, drawn.pictures.len()), (30.0, 30));
        let alpha = |at: usize, x: usize| {
            let texture = gdk::Texture::from_bytes(&drawn.pictures[at]).unwrap();
            let mut pixels = vec![0; 160 * 160 * 4];
            texture.download(&mut pixels, 160 * 4);
            pixels[(80 * 160 + x) * 4 + 3]
        };
        assert_eq!((alpha(0, 40), alpha(0, 120)), (255, 0));
        assert_eq!((alpha(29, 40), alpha(29, 120)), (0, 255));
        // WebKit hangs or crashes as it is cleaned up after a test, which has a
        // thread of its own. The app has it on the main one.
        println!("drawn");
        unsafe { libc::_exit(0) };
    }
}
