//! What is attached to a chat message: pictures, fetched as they come into
//! view, sound and video that play in place, and files.

use super::chat_pane::Pane;
use super::chats::{kind_text, service_name};
use super::i18n::{because, t, tf};
use super::stickers::{self, Moving, moving};
use super::{Window, label, str_of};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// Pictures up to this size are fetched as they come into view.
const FETCHED_UNASKED: u64 = 10 * 1024 * 1024;
const BOX: f64 = 320.0;
const STICKER_BOX: f64 = 160.0;
/// The side of the picture in a quote.
const QUOTED: i32 = 36;

pub fn is_picture(media: &Value) -> bool {
    let kind = media["kind"].as_str();
    match media["mime"].as_str() {
        Some("image/jpeg" | "image/png" | "image/webp" | "image/gif") => {
            matches!(kind, Some("photo" | "sticker" | "animation"))
        }
        // Signal's that move, and Matrix's that don't say what they are.
        Some("image/apng" | "") => kind == Some("sticker"),
        _ => false,
    }
}

/// What to call a file when it is opened or saved; many have no name.
fn name_of(media: &Value, message: i64, file: &str) -> String {
    let name = str_of(media, "name");
    if !name.is_empty() {
        return name;
    }
    let end = file.rsplit('/').next().unwrap_or_default();
    let end = end.rsplit_once('.').map(|(_, end)| format!(".{end}"));
    let kind = str_of(media, "kind");
    format!("{kind}-{message}{}", end.unwrap_or_default())
}

pub fn duration(ms: u64) -> String {
    let seconds = (ms + 500) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How large a picture is shown, so that its place is kept from the start and
/// nothing moves when it comes.
fn shown_size(media: &Value) -> (i32, i32) {
    let limit = if media["kind"] == "sticker" {
        STICKER_BOX
    } else {
        BOX
    };
    let side = |key: &str| media[key].as_f64().filter(|side| *side > 0.0);
    match (side("width"), side("height")) {
        (Some(width), Some(height)) => {
            let scale = (limit / width).min(limit / height).min(1.0);
            let shown = |side: f64| (side * scale).round().max(1.0) as i32;
            (shown(width), shown(height))
        }
        _ => (200, 150),
    }
}

/// Stop what plays in `widget`.
pub fn pause_all(widget: &gtk::Widget) {
    let playing = if let Some(controls) = widget.downcast_ref::<gtk::MediaControls>() {
        controls.media_stream()
    } else {
        let video = widget.downcast_ref::<gtk::Video>();
        video.and_then(|video| video.media_stream())
    };
    if let Some(playing) = playing {
        return playing.pause();
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        pause_all(&widget);
        child = widget.next_sibling();
    }
}

pub struct MediaView {
    pane: Weak<Pane>,
    place: gtk::Box,
    message: i64,
    index: usize,
    media: Value,
    /// Its key in the core's media, once it is here.
    file: RefCell<String>,
    covered: Cell<bool>,
    busy: Cell<bool>,
    failed: RefCell<String>,
    /// A sticker that can't be shown here is a file like others.
    unshown: Cell<bool>,
    /// Whether it could be fetched, and the account was paused, when drawn.
    drawn: Cell<(bool, bool)>,
}

/// What an attachment is, wherever its file may be.
fn without_file(media: &Value) -> Value {
    let mut media = media.clone();
    if let Some(media) = media.as_object_mut() {
        media.remove("file");
    }
    media
}

/// What a lifted spoiler is kept by: another file may take an attachment's
/// place.
fn uncovering(message: i64, index: usize, media: &Value) -> (i64, usize, String) {
    (message, index, media["id"].to_string())
}

/// One attachment of a message, in the place it keeps.
pub fn media_view(pane: &Rc<Pane>, message: i64, index: usize, media: &Value) -> gtk::Box {
    let known = pane.media.borrow().get(&(message, index)).cloned();
    if let Some(known) = known.filter(|known| without_file(&known.media) == without_file(media)) {
        if let Some(old) = known.place.parent().and_downcast::<gtk::Box>() {
            old.remove(&known.place);
        }
        known.follow(&str_of(media, "file"));
        return known.place.clone();
    }
    let view = Rc::new(MediaView {
        pane: Rc::downgrade(pane),
        place: gtk::Box::new(gtk::Orientation::Vertical, 0),
        message,
        index,
        media: media.clone(),
        file: RefCell::new(str_of(media, "file")),
        covered: Cell::new(
            media["spoiler"] == true
                && !pane
                    .uncovered
                    .borrow()
                    .contains(&uncovering(message, index, media)),
        ),
        busy: Cell::new(false),
        failed: RefCell::default(),
        unshown: Cell::default(),
        drawn: Cell::default(),
    });
    view.draw();
    let place = view.place.clone();
    // Kept there for as long as the message is shown.
    pane.media.borrow_mut().insert((message, index), view);
    place
}

/// The small picture beside the words of a quote of `message`, whose first
/// attachment is `media`. None for one that is covered or can't be had.
pub fn quoted_picture(pane: &Rc<Pane>, message: i64, media: &Value) -> Option<gtk::Overlay> {
    if !is_picture(media) || media["spoiler"] == true {
        return None;
    }
    let w = pane.window()?;
    let key = str_of(media, "file");
    let small = media["size"].as_u64().unwrap_or_default() <= FETCHED_UNASKED;
    let kept = w.core.media_file(&key).is_some();
    let here = kept && !w.core.is_elsewhere(&key);
    if !here && !(small && (kept || pane.can_download())) {
        return None;
    }
    let shown = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .can_shrink(true)
        .build();
    // Laid over a box of the size it gets, as it would ask for its own.
    let room = gtk::Box::new(gtk::Orientation::Vertical, 0);
    room.set_size_request(QUOTED, QUOTED);
    let place = gtk::Overlay::builder()
        .child(&room)
        .valign(gtk::Align::Center)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["chat-quoted-picture", "chat-awaited"])
        .build();
    place.add_overlay(&shown);
    let (weak, account, media) = (Rc::downgrade(&w), pane.key.0.clone(), media.clone());
    let (shown, around) = (shown.downgrade(), place.downgrade());
    pane.when_seen(place.upcast_ref(), move || {
        let Some(w) = weak.upgrade() else { return };
        let (key, account, media) = (key.clone(), account.clone(), media.clone());
        let (shown, around) = (shown.clone(), around.clone());
        glib::spawn_future_local(async move {
            let mut path = None;
            if !key.is_empty() {
                path = w.core.fetch_media(&key).await.ok();
            }
            if path.is_none() && small {
                let got = w.download_chat_file(&account, message, 0, &media).await;
                if let Ok(key) = got {
                    path = w.core.fetch_media(&key).await.ok();
                }
            }
            let mut texture = None;
            if let Some(path) = path {
                // Room for scaled displays, and for what is cut off a long one.
                let read =
                    gio::spawn_blocking(move || crate::details::thumbnail(&path, 4 * QUOTED));
                texture = read.await.ok().flatten();
            }
            let (Some(shown), Some(place)) = (shown.upgrade(), around.upgrade()) else {
                return;
            };
            // The words do without one that can't be had.
            place.set_visible(texture.is_some());
            shown.set_paintable(texture.as_ref());
            place.remove_css_class("chat-awaited");
        });
    });
    Some(place)
}

/// Show the picture with `key` among those of the chat that are here, but for
/// those still covered.
fn show_pictures(pane: &Rc<Pane>, key: &str) {
    let Some(w) = pane.window() else { return };
    let mut all: Vec<Rc<MediaView>> = pane.media.borrow().values().cloned().collect();
    all.sort_by_key(|view| (view.message, view.index));
    let shots: Vec<crate::gallery::Shot> = all
        .iter()
        .filter(|view| is_picture(&view.media) && !view.covered.get())
        .filter_map(|view| {
            let key = view.file.borrow().clone();
            let here = w.core.media_file(&key).is_some() && !w.core.is_elsewhere(&key);
            let name = name_of(&view.media, view.message, &key);
            here.then(|| w.file_shot(&key, &name, ""))
        })
        .collect();
    if let Some(at) = shots.iter().position(|shot| shot.key == key) {
        w.look_at(shots, at);
    }
}

impl MediaView {
    pub fn is_in(&self, widget: &gtk::Box) -> bool {
        self.place.is_ancestor(widget)
    }

    fn can_fetch(&self) -> bool {
        self.pane.upgrade().is_some_and(|pane| pane.can_download())
    }

    fn state(&self) -> (bool, bool) {
        let paused = self.pane.upgrade().is_some_and(|pane| pane.is_paused());
        (self.can_fetch(), paused)
    }

    /// Its message is drawn anew, with `file` as the core has it now.
    fn follow(self: &Rc<Self>, file: &str) {
        let known = self.file.borrow().clone();
        let is_there = |key: &str| {
            let w = self.pane.upgrade().and_then(|pane| pane.window());
            let path = w.and_then(|w| w.core.media_file(key));
            path.is_some_and(|path| path.exists())
        };
        // Fetched just now, the message may not say so yet.
        let moved = file != known && (!file.is_empty() || !is_there(&known));
        if moved && !self.busy.get() {
            self.file.replace(file.to_string());
            self.draw();
        } else if known.is_empty() && self.drawn.get() != self.state() {
            self.draw();
        }
    }

    fn draw(self: &Rc<Self>) {
        let Some(pane) = self.pane.upgrade() else {
            return;
        };
        let place = &self.place;
        self.drawn.set(self.state());
        while let Some(old) = place.first_child() {
            place.remove(&old);
        }
        let Some(w) = pane.window() else { return };
        let (media, file) = (&self.media, self.file.borrow().clone());
        let kept = w.core.media_file(&file);
        let reachable = kept.is_some() || self.can_fetch();
        let here = kept.filter(|_| !w.core.is_elsewhere(&file));
        let mime = str_of(media, "mime");
        if self.covered.get() && reachable {
            let button = gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("view-conceal-symbolic")
                        .label(t("chats.coveredMedia"))
                        .build(),
                )
                .build();
            let this = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(this) = this.upgrade() {
                    this.covered.set(false);
                    if let Some(pane) = this.pane.upgrade() {
                        let shown = uncovering(this.message, this.index, &this.media);
                        pane.uncovered.borrow_mut().insert(shown);
                    }
                    this.draw();
                }
            });
            return place.append(&button);
        }
        let shown = is_picture(media) || moving(media).is_some();
        if shown && !self.unshown.get() && reachable {
            return place.append(&self.picture(&w, &pane, here));
        }
        if let Some(path) = &here {
            if mime.starts_with("video/") && !self.unshown.get() {
                let video = gtk::Video::for_filename(Some(path));
                let (width, height) = shown_size(media);
                video.set_size_request(width.max(240), height.max(135));
                video.add_css_class("chat-picture");
                video.set_overflow(gtk::Overflow::Hidden);
                return place.append(&video);
            }
            if mime.starts_with("audio/") {
                let sound = gtk::MediaFile::for_filename(path);
                let controls = gtk::MediaControls::new(Some(&sound));
                controls.set_size_request(280, -1);
                return place.append(&controls);
            }
        }
        place.append(&self.file_button(&w, reachable));
    }

    fn picture(
        self: &Rc<Self>,
        w: &Rc<Window>,
        pane: &Rc<Pane>,
        here: Option<std::path::PathBuf>,
    ) -> gtk::Button {
        let (width, height) = shown_size(&self.media);
        let button = gtk::Button::builder()
            .css_classes(["flat", "chat-picture"])
            .halign(gtk::Align::Start)
            .overflow(gtk::Overflow::Hidden)
            .width_request(width)
            .height_request(height)
            .build();
        let name = match str_of(&self.media, "name") {
            name if name.is_empty() => kind_text(&str_of(&self.media, "kind")).to_string(),
            name => name,
        };
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        if let Some(path) = here {
            let shown = gtk::Picture::builder()
                .content_fit(gtk::ContentFit::Contain)
                .can_shrink(true)
                .build();
            // Laid over a box of the size it gets, as it would ask for its own,
            // which is larger.
            let room = gtk::Box::new(gtk::Orientation::Vertical, 0);
            room.set_size_request(width, height);
            let place = gtk::Overlay::builder().child(&room).build();
            place.add_overlay(&shown);
            button.set_child(Some(&place));
            let key = self.file.borrow().clone();
            let named = name_of(&self.media, self.message, &key);
            w.drag_attachment(&button, &key, &named);
            if let Some(how) = moving(&self.media) {
                self.move_sticker(w, pane, &button, &shown, how, path);
                return button;
            }
            let shown = shown.downgrade();
            // Twice as large as shown, for scaled displays: a photo in full
            // takes tens of megabytes.
            let size = 2 * width.max(height);
            let this = Rc::downgrade(self);
            pane.when_seen(button.upcast_ref(), move || {
                let (this, shown, path) = (this.clone(), shown.clone(), path.clone());
                glib::spawn_future_local(async move {
                    let read = gio::spawn_blocking(move || crate::details::thumbnail(&path, size));
                    let texture = read.await.ok().flatten();
                    let Some(shown) = shown.upgrade() else { return };
                    shown.set_paintable(texture.as_ref());
                    if let Some(this) = this.upgrade().filter(|_| texture.is_none()) {
                        this.cannot_show();
                    }
                });
            });
            let pane = Rc::downgrade(pane);
            button.connect_clicked(move |_| {
                if let Some(pane) = pane.upgrade() {
                    show_pictures(&pane, &key);
                }
            });
            return button;
        }
        button.add_css_class("chat-awaited");
        let failed = self.failed.borrow().clone();
        let size = self.media["size"].as_u64().unwrap_or_default();
        let unasked = failed.is_empty() && size <= FETCHED_UNASKED;
        if self.busy.get() || unasked {
            button.set_child(Some(&adw::Spinner::new()));
        } else {
            button.set_icon_name(if failed.is_empty() {
                "folder-download-symbolic"
            } else {
                "dialog-error-symbolic"
            });
            button.set_tooltip_text(Some(if failed.is_empty() {
                t("chats.download")
            } else {
                t("chats.downloadFailed")
            }));
        }
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.fetch(false);
            }
        });
        if unasked && !self.busy.get() {
            let this = Rc::downgrade(self);
            pane.when_seen(button.upcast_ref(), move || {
                if let Some(this) = this.upgrade() {
                    this.fetch(false);
                }
            });
        }
        button
    }

    /// Offer the file of a sticker that turned out not to be one to show.
    fn cannot_show(self: &Rc<Self>) {
        if self.media["kind"] == "sticker" && !self.unshown.replace(true) {
            self.draw();
        }
    }

    /// Have the sticker at `path` move on `shown` once it is seen. A click on
    /// its `button` stops it, or starts it again.
    fn move_sticker(
        self: &Rc<Self>,
        w: &Rc<Window>,
        pane: &Rc<Pane>,
        button: &gtk::Button,
        shown: &gtk::Picture,
        how: Moving,
        path: std::path::PathBuf,
    ) {
        // Where the desktop shows no animations, it waits for the click.
        let still = Rc::new(Cell::new(!button.settings().is_gtk_enable_animations()));
        button.connect_clicked({
            let still = still.clone();
            move |_| still.set(!still.get())
        });
        let (width, height) = shown_size(&self.media);
        let scale = w.window.scale_factor().clamp(1, 3);
        let size = (width * scale, height * scale);
        let (this, shown) = (Rc::downgrade(self), shown.downgrade());
        let stickers = w.stickers.clone();
        pane.when_seen(button.upcast_ref(), move || {
            let Some(shown) = shown.upgrade() else { return };
            let this = this.clone();
            let failed = move || {
                // Not at once: what failed may still be using the picture.
                let this = this.clone();
                glib::idle_add_local_once(move || {
                    if let Some(this) = this.upgrade() {
                        this.cannot_show();
                    }
                });
            };
            stickers::show(
                &stickers,
                &shown,
                how,
                path.clone(),
                size,
                still.clone(),
                failed,
            );
        });
    }

    fn file_button(self: &Rc<Self>, w: &Rc<Window>, reachable: bool) -> gtk::Button {
        let media = &self.media;
        let file = self.file.borrow().clone();
        let mime = str_of(media, "mime");
        let kind = match kind_text(&str_of(media, "kind")) {
            "" => t("chats.mediaFile"),
            kind => kind,
        };
        let name = match str_of(media, "name") {
            name if name.is_empty() => kind.to_string(),
            name => name,
        };
        let failed = self.failed.borrow().clone();
        let number = |key: &str| media[key].as_u64().filter(|number| *number > 0);
        let details: Vec<String> = [
            number("duration_ms").map(duration),
            number("size").map(|size| glib::format_size(size).to_string()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.append(&label(&name, &[]));
        if !failed.is_empty() {
            let says = t("chats.downloadFailed");
            words.append(&label(says, &["caption", "error"]));
        } else if !details.is_empty() {
            words.append(&label(&details.join(" · "), &["caption", "dim-label"]));
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&gtk::Image::from_icon_name(if mime.starts_with("audio/") {
            "audio-x-generic-symbolic"
        } else if mime.starts_with("video/") {
            "video-x-generic-symbolic"
        } else {
            "text-x-generic-symbolic"
        }));
        line.append(&words);
        if self.busy.get() {
            line.append(&adw::Spinner::new());
        } else if (file.is_empty() || w.core.is_elsewhere(&file)) && reachable {
            line.append(&gtk::Image::from_icon_name("folder-download-symbolic"));
        }
        let button = gtk::Button::builder()
            .child(&line)
            .halign(gtk::Align::Start)
            .css_classes(["chat-file"])
            .sensitive(reachable && !self.busy.get())
            .build();
        if !reachable {
            let paused = self.pane.upgrade().is_some_and(|pane| pane.is_paused());
            let service = self
                .pane
                .upgrade()
                .map(|pane| pane.service())
                .unwrap_or_default();
            button.set_tooltip_text(Some(&if paused {
                t("chats.pausedMedia").to_string()
            } else {
                tf(
                    "chats.mediaElsewhere",
                    &[("service", &service_name(&service))],
                )
            }));
        }
        if !file.is_empty() {
            let named = name_of(media, self.message, &file);
            w.drag_attachment(&button, &file, &named);
        }
        // Sound and pictures show here once fetched. The rest opens elsewhere.
        let shows =
            mime.starts_with("audio/") || (mime.starts_with("video/") && !self.unshown.get());
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.fetch(!shows);
            }
        });
        button
    }

    // feature: chat.media
    /// Get the file, unless it is here, and `open` it.
    fn fetch(self: &Rc<Self>, open: bool) {
        let Some(pane) = self.pane.upgrade() else {
            return;
        };
        let Some(w) = pane.window() else { return };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let mut key = this.file.borrow().clone();
            if key.is_empty() || w.core.is_elsewhere(&key) {
                if this.busy.replace(true) {
                    return;
                }
                this.failed.take();
                this.draw();
                let account = &pane.key.0;
                // One a server has may have been dropped there since: then it
                // is downloaded like one it never had.
                if key.is_empty() || w.core.fetch_media(&key).await.is_err() {
                    let (message, index) = (this.message, this.index);
                    let got = w.download_chat_file(account, message, index, &this.media);
                    let got = match got.await {
                        Ok(file) => w.core.fetch_media(&file).await.map(|_| file),
                        Err(err) => Err(err),
                    };
                    match got {
                        Ok(file) => {
                            this.file.replace(file.clone());
                            key = file;
                        }
                        Err(err) => {
                            this.failed.replace(err);
                            key.clear();
                        }
                    }
                }
                this.busy.set(false);
                this.draw();
            }
            if open && !key.is_empty() {
                w.open_attachment(&key, &name_of(&this.media, this.message, &key));
            }
        });
    }
}

impl Window {
    async fn download_chat_file(
        &self,
        account: &str,
        message: i64,
        index: usize,
        media: &Value,
    ) -> Result<String, String> {
        let params = json!({
            "account_id": account, "message_id": message, "index": index, "id": media["id"],
        });
        let got = self.core.call("chat.download", params).await?;
        match str_of(&got, "file") {
            file if file.is_empty() => Err(t("mobile.status.attachmentNotCached").to_string()),
            file => Ok(file),
        }
    }

    pub fn save_chat_media(
        self: &Rc<Self>,
        account: &str,
        message: i64,
        index: usize,
        media: &Value,
    ) {
        let (w, account, media) = (self.clone(), account.to_string(), media.clone());
        glib::spawn_future_local(async move {
            let key = match str_of(&media, "file") {
                file if file.is_empty() => {
                    w.download_chat_file(&account, message, index, &media).await
                }
                file => Ok(file),
            };
            match key {
                Ok(key) => w.save_attachment(&key, &name_of(&media, message, &key)),
                Err(err) => w.say(&because(t("common.downloadFailed"), &err)),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_shape_within_the_box() {
        let photo = json!({ "kind": "photo", "width": 1600, "height": 800 });
        assert_eq!(shown_size(&photo), (320, 160));
        let small = json!({ "kind": "photo", "width": 40, "height": 20 });
        assert_eq!(shown_size(&small), (40, 20));
        let sticker = json!({ "kind": "sticker", "width": 512, "height": 512 });
        assert_eq!(shown_size(&sticker), (160, 160));
        assert_eq!(shown_size(&json!({ "width": 0 })), (200, 150));
    }

    #[test]
    fn a_file_without_a_name_gets_one() {
        let voice = json!({ "kind": "voice", "name": "" });
        assert_eq!(name_of(&voice, 7, "chats/a/b1.ogg"), "voice-7.ogg");
        assert_eq!(name_of(&voice, 7, "chats/a.b/c"), "voice-7");
        assert_eq!(name_of(&json!({ "name": "a.pdf" }), 7, "x"), "a.pdf");
        assert_eq!(duration(61_400), "1:01");
    }

    #[test]
    fn only_what_can_be_drawn_counts_as_a_picture() {
        assert!(is_picture(&json!({ "kind": "photo", "mime": "image/png" })));
        assert!(!is_picture(&json!({ "kind": "file", "mime": "image/png" })));
        assert!(!is_picture(
            &json!({ "kind": "animation", "mime": "video/mp4" })
        ));
        let sticker = |mime: &str| json!({ "kind": "sticker", "mime": mime });
        assert!(is_picture(&sticker("image/webp")));
        assert!(is_picture(&sticker("image/apng")));
        assert!(is_picture(&sticker("")));
        assert!(!is_picture(&sticker("application/x-tgsticker")));
        assert!(!is_picture(&json!({ "kind": "photo", "mime": "" })));
    }
}
