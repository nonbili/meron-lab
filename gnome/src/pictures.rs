//! Senders' pictures, from Gravatar or their domain's icon, where the user
//! asked for them: looking one up tells those services about the sender, so
//! it is off until switched on, as in Meron. Initials stand in otherwise.

use super::{Window, str_of};
use adw::prelude::*;
use base64::Engine as _;
use gtk::{gdk, glib, graphene, gsk};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// Lookups wait on the network, so only a few run at once.
const AT_ONCE: usize = 3;
/// Pictures kept before starting over.
const KEPT: usize = 512;

pub const PREF: &str = "show_real_avatars";

#[derive(Default)]
pub struct Pictures {
    on: Cell<bool>,
    found: RefCell<HashMap<String, Option<gdk::Paintable>>>,
    /// Who waits for each address's picture.
    waiting: RefCell<HashMap<String, Vec<glib::WeakRef<adw::Avatar>>>>,
    queue: RefCell<Vec<String>>,
    running: Cell<usize>,
}

/// The picture in a data URL.
fn decode(src: &str) -> Option<Vec<u8>> {
    let (_, data) = src.strip_prefix("data:")?.split_once(";base64,")?;
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// A domain's icon is often only 32 pixels wide: stretched over the whole
/// avatar it blurs, so it sits small on a white disc, as in Meron.
fn on_disc(icon: &gdk::Texture) -> Option<gdk::Paintable> {
    const SIZE: f32 = 96.0;
    const ICON: f32 = SIZE * 0.58;
    let (width, height) = (icon.width() as f32, icon.height() as f32);
    let scale = ICON / width.max(height);
    let (width, height) = (width * scale, height * scale);
    let snapshot = gtk::Snapshot::new();
    let whole = graphene::Rect::new(0.0, 0.0, SIZE, SIZE);
    snapshot.append_color(&gdk::RGBA::WHITE, &whole);
    snapshot.append_scaled_texture(
        icon,
        gsk::ScalingFilter::Trilinear,
        &graphene::Rect::new((SIZE - width) / 2.0, (SIZE - height) / 2.0, width, height),
    );
    // A faint ring, or the disc is lost on a white list.
    snapshot.append_border(
        &gsk::RoundedRect::from_rect(whole, SIZE / 2.0),
        &[2.0; 4],
        &[gdk::RGBA::new(0.0, 0.0, 0.0, 0.08); 4],
    );
    snapshot.to_paintable(Some(&graphene::Size::new(SIZE, SIZE)))
}

impl Window {
    pub async fn read_pictures_pref(&self) {
        let prefs = self
            .core
            .call("app.prefsGet", json!({ "keys": [PREF] }))
            .await;
        if let Ok(prefs) = prefs {
            self.pictures.on.set(prefs["prefs"][PREF] == true);
        }
    }

    pub fn show_pictures(&self) -> bool {
        self.pictures.on.get()
    }

    pub fn set_show_pictures(self: &Rc<Self>, on: bool) {
        self.pictures.on.set(on);
        if !on {
            // Nobody still waiting is looked up.
            self.pictures.queue.borrow_mut().clear();
            self.pictures.waiting.borrow_mut().clear();
        }
        self.clone().reload_quiet();
    }

    // feature: contacts.avatars
    /// Give `avatar` the picture of `address` once it is on screen, if one is
    /// found and wanted.
    pub fn picture(self: &Rc<Self>, avatar: &adw::Avatar, address: &str) {
        let address = address.trim().to_lowercase();
        if !self.pictures.on.get() || !address.contains('@') {
            return;
        }
        if let Some(known) = self.pictures.found.borrow().get(&address) {
            avatar.set_custom_image(known.as_ref());
            return;
        }
        let w = Rc::downgrade(self);
        let asked = Cell::new(false);
        avatar.connect_map(move |avatar| {
            // Switched off since, it asks nobody.
            let on = w.upgrade().filter(|w| w.pictures.on.get());
            let Some(w) = on.filter(|_| !asked.replace(true)) else {
                return;
            };
            if let Some(known) = w.pictures.found.borrow().get(&address) {
                avatar.set_custom_image(known.as_ref());
                return;
            }
            let mut waiting = w.pictures.waiting.borrow_mut();
            let others = waiting.entry(address.clone()).or_default();
            if others.is_empty() {
                w.pictures.queue.borrow_mut().push(address.clone());
            }
            others.push(avatar.downgrade());
            drop(waiting);
            w.look_up_pictures();
        });
    }

    fn look_up_pictures(self: &Rc<Self>) {
        while self.pictures.running.get() < AT_ONCE {
            // The latest asked for is what is on screen now.
            let Some(address) = self.pictures.queue.borrow_mut().pop() else {
                return;
            };
            self.pictures.running.set(self.pictures.running.get() + 1);
            let w = self.clone();
            glib::spawn_future_local(async move {
                let params = json!({ "email": address, "size": 96 });
                let answer = w.core.call("avatar.resolve", params).await;
                let picture = answer
                    .as_ref()
                    .ok()
                    .and_then(|answer: &Value| decode(&str_of(answer, "src")))
                    .and_then(|data| gdk::Texture::from_bytes(&glib::Bytes::from_owned(data)).ok())
                    .and_then(|texture| match &answer {
                        Ok(answer) if answer["kind"] == "favicon" => on_disc(&texture),
                        _ => Some(texture.upcast()),
                    });
                let waiting = w.pictures.waiting.borrow_mut().remove(&address);
                for avatar in waiting.into_iter().flatten() {
                    if let Some(avatar) = avatar.upgrade() {
                        avatar.set_custom_image(picture.as_ref());
                    }
                }
                // A lookup that failed may do better later.
                if answer.is_ok() {
                    let mut found = w.pictures.found.borrow_mut();
                    if found.len() >= KEPT {
                        found.clear();
                    }
                    found.insert(address, picture);
                }
                w.pictures.running.set(w.pictures.running.get() - 1);
                w.look_up_pictures();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_from_a_data_url() {
        assert_eq!(decode("data:image/png;base64,aGk=").unwrap(), b"hi");
        assert_eq!(decode(""), None);
        assert_eq!(decode("https://example.org/a.png"), None);
    }
}
