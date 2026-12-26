//! What is attached to a chat message: pictures, fetched as they come into
//! view, sound and video that play in place, and files.

use super::chat_pane::Pane;
use super::chats::{kind_text, service_name};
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

pub fn is_picture(media: &Value) -> bool {
    matches!(
        media["kind"].as_str(),
        Some("photo" | "sticker" | "animation")
    ) && matches!(
        media["mime"].as_str(),
        Some("image/jpeg" | "image/png" | "image/webp" | "image/gif")
    )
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
        drawn: Cell::default(),
    });
    view.draw();
    let place = view.place.clone();
    // Kept there for as long as the message is shown.
    pane.media.borrow_mut().insert((message, index), view);
    place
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
                        .label("Hidden. Click to show it.")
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
        if is_picture(media) && reachable {
            return place.append(&self.picture(&w, &pane, here));
        }
        if let Some(path) = &here {
            if mime.starts_with("video/") {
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
            button.set_child(Some(&shown));
            let shown = shown.downgrade();
            // Twice as large as shown, for scaled displays: a photo in full
            // takes tens of megabytes.
            let size = 2 * width.max(height);
            pane.when_seen(button.upcast_ref(), move || {
                let (shown, path) = (shown.clone(), path.clone());
                glib::spawn_future_local(async move {
                    let read = gio::spawn_blocking(move || crate::details::thumbnail(&path, size));
                    let texture = read.await.ok().flatten();
                    if let Some(shown) = shown.upgrade() {
                        shown.set_paintable(texture.as_ref());
                    }
                });
            });
            let key = self.file.borrow().clone();
            let named = name_of(&self.media, self.message, &key);
            w.drag_attachment(&button, &key, &named);
            let w = Rc::downgrade(w);
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.open_attachment(&key, &named);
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
                "Download"
            } else {
                "Couldn’t be downloaded. Click to try again."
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

    fn file_button(self: &Rc<Self>, w: &Rc<Window>, reachable: bool) -> gtk::Button {
        let media = &self.media;
        let file = self.file.borrow().clone();
        let mime = str_of(media, "mime");
        let kind = match kind_text(&str_of(media, "kind")) {
            "" => "File",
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
            let says = "Couldn’t be downloaded. Click to try again.";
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
                "This account is paused. Resume it to download this.".to_string()
            } else {
                format!(
                    "Open it in {}: Meron can’t show its attachments yet.",
                    service_name(&service)
                )
            }));
        }
        if !file.is_empty() {
            let named = name_of(media, self.message, &file);
            w.drag_attachment(&button, &file, &named);
        }
        // Sound and pictures show here once fetched. The rest opens elsewhere.
        let shows = mime.starts_with("audio/") || mime.starts_with("video/");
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
            file if file.is_empty() => Err("it isn't there".to_string()),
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
                Err(err) => w.say(&format!("Couldn't download it: {err}")),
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
    }
}
