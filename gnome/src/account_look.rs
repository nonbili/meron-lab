//! How an account looks and what it keeps: its color and picture, the
//! background and formatting of its conversations, its place in the list, and
//! where its sent mail and accepted invitations go.

use super::i18n::{because, t, tf};
use super::{Window, ask, is_feeds, str_of};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::rc::Rc;

/// The largest pictures taken, as on desktop.
const AVATAR_MAX: usize = 5 * 1024 * 1024;
const WALLPAPER_MAX: usize = 10 * 1024 * 1024;

const PICTURES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

/// Meron's backgrounds that are pictures, by the ID it stores. Its drawn
/// patterns are the other apps' own; an account set to one shows plain here.
const WALLPAPERS: [(&str, &str); 14] = [
    ("aurora", "Aurora"),
    ("breeze", "Soft breeze"),
    ("desert", "Desert dunes"),
    ("forest", "Forest mist"),
    ("galaxy", "Spiral galaxy"),
    ("marble", "Sleek marble"),
    ("mountain", "Mountain range"),
    ("nebula", "Nebula"),
    ("ocean", "Tranquil ocean"),
    ("raindrops", "Raindrops"),
    ("sakura", "Sakura watercolor"),
    ("shapes", "Abstract shapes"),
    ("sunset", "Sunset glow"),
    ("vintage", "Vintage parchment"),
];

/// What a picture is by its first bytes, whatever its name says.
pub fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn hex(color: &gdk::RGBA) -> String {
    let part = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        part(color.red()),
        part(color.green()),
        part(color.blue())
    )
}

impl Window {
    /// The account's picture, or its initials.
    pub fn account_avatar(&self, account: &Value, size: i32) -> adw::Avatar {
        let label = crate::account_name(account);
        let avatar = crate::avatar::new(size, Some(&label), true);
        // A disk, as Meron has it, is hard to make out this small.
        if account["id"] == "local" {
            avatar.set_show_initials(false);
            avatar.set_icon_name(Some("folder-symbolic"));
        }
        let picture = self.kept_picture(&str_of(account, "avatar_url"));
        avatar.set_custom_image(picture.as_ref());
        avatar
    }

    /// The picture and name of the account `id`.
    pub fn account_line(&self, id: &str) -> gtk::Box {
        let account = self.account(id).unwrap_or_default();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&self.account_avatar(&account, 20));
        let name = crate::account_name(&account);
        line.append(&crate::label(&name, &[]));
        line
    }

    /// The accounts of a drop-down of their ids, each by its picture and name.
    /// The rows of `choice`, where given, mark the one chosen in it.
    pub fn account_lines(
        self: &Rc<Self>,
        choice: Option<&gtk::DropDown>,
    ) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let (w, choice) = (Rc::downgrade(self), choice.map(|choice| choice.downgrade()));
        factory.connect_bind(move |_, item| {
            let (Some(w), Some(item)) = (w.upgrade(), item.downcast_ref::<gtk::ListItem>()) else {
                return;
            };
            let id = item.item().and_downcast::<gtk::StringObject>();
            let line = w.account_line(&id.map(|id| id.string()).unwrap_or_default());
            if let Some(choice) = choice.as_ref().and_then(|choice| choice.upgrade()) {
                let mark = gtk::Image::from_icon_name("object-select-symbolic");
                let at = item.position();
                choice
                    .bind_property("selected", &mark, "opacity")
                    .transform_to(move |_, chosen: u32| Some(if chosen == at { 1.0 } else { 0.0 }))
                    .sync_create()
                    .build();
                line.append(&mark);
            }
            item.set_child(Some(&line));
        });
        factory
    }

    /// A row of a list that mixes accounts, with a bar in its account's color
    /// along its edge, as in Meron. An account without a color has none.
    pub fn with_account_bar(&self, row: &gtk::Box, id: &str) -> gtk::Widget {
        let color = self
            .account(id)
            .and_then(|account| gdk::RGBA::parse(account["color"].as_str()?).ok());
        let Some(color) = color else {
            return row.clone().upcast();
        };
        let bar = gtk::DrawingArea::builder()
            .content_width(3)
            .halign(gtk::Align::Start)
            .can_target(false)
            // Said by the row already, which names who wrote.
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        bar.add_css_class("account-bar");
        bar.set_draw_func(move |_, cr, width, height| {
            use std::f64::consts::PI;
            let (radius, height) = (f64::from(width) / 2.0, f64::from(height));
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                color.alpha().into(),
            );
            cr.arc(radius, radius, radius, PI, 2.0 * PI);
            cr.arc(radius, height - radius, radius, 0.0, PI);
            // A failed fill only leaves the bar out.
            let _ = cr.fill();
        });
        let marked = gtk::Overlay::builder().child(row).build();
        marked.add_overlay(&bar);
        marked.upcast()
    }

    /// Whether the picture at `url` is already on disk locally (without
    /// decoding it or triggering a server fetch).
    pub fn has_kept_picture(&self, url: &str) -> bool {
        let Some(key) = url.strip_prefix("/media/") else {
            return false;
        };
        !self.core.is_elsewhere(key) && self.core.media_file(key).is_some_and(|file| file.is_file())
    }

    /// The picture at an address Meron keeps its own pictures by. One still on
    /// a server is fetched, and announced once it is here.
    pub fn kept_picture(&self, url: &str) -> Option<gdk::Texture> {
        let key = url.strip_prefix("/media/")?;
        let file = self.core.media_file(key)?;
        if self.core.is_elsewhere(key) {
            let (core, key) = (self.core.clone(), key.to_string());
            glib::spawn_future_local(async move {
                if core.fetch_picture(&key).await.is_some() {
                    core.announce(crate::server::PICTURED, Value::Null);
                }
            });
            return None;
        }
        gdk::Texture::from_filename(file).ok()
    }

    // feature: accounts.appearance
    pub fn picture_row(self: &Rc<Self>, account: &Value) -> adw::ActionRow {
        let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
        self.picture_choice(
            &str_of(account, "id"),
            &self.account_avatar(account, 40),
            move |url| {
                let params = json!({ "account": id, "avatar_url": url });
                let w = w.upgrade();
                async move {
                    match w {
                        Some(w) => w.set_account("account.setAvatar", params).await,
                        None => false,
                    }
                }
            },
        )
    }

    /// The picture something has, to choose another or take it away. `set`
    /// takes its address, empty for none, and says whether it took.
    pub fn picture_choice<F: Future<Output = bool> + 'static>(
        self: &Rc<Self>,
        id: &str,
        avatar: &adw::Avatar,
        set: impl Fn(String) -> F + 'static,
    ) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(t("settings.account.chooseAvatarImage"))
            .build();
        row.add_prefix(avatar);
        let choose = gtk::Button::builder()
            .label(t("buttons.select"))
            .valign(gtk::Align::Center)
            .build();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(t("settings.account.removeAvatar"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(avatar.custom_image().is_some())
            .build();
        // A picture from here can't be put on a server.
        if self.server().is_some() {
            choose.set_visible(false);
            row.set_visible(avatar.custom_image().is_some());
        }
        row.add_suffix(&remove);
        row.add_suffix(&choose);
        let set = {
            let w = Rc::downgrade(self);
            let (avatar, remove) = (avatar.downgrade(), remove.downgrade());
            Rc::new(move |url: String| {
                let (held, w) = (set(url.clone()), w.clone());
                let (avatar, remove) = (avatar.clone(), remove.clone());
                glib::spawn_future_local(async move {
                    if !held.await {
                        return;
                    }
                    if let (Some(w), Some(avatar), Some(remove)) =
                        (w.upgrade(), avatar.upgrade(), remove.upgrade())
                    {
                        avatar.set_custom_image(w.kept_picture(&url).as_ref());
                        remove.set_visible(!url.is_empty());
                    }
                });
            })
        };
        let clearing = set.clone();
        remove.connect_clicked(move |_| clearing(String::new()));
        let (w, id) = (Rc::downgrade(self), id.to_string());
        choose.connect_clicked(move |_| {
            let Some(w) = w.upgrade() else { return };
            let (id, set) = (id.clone(), set.clone());
            glib::spawn_future_local(async move {
                if let Some(url) = w.pick_picture(&id, "avatars", AVATAR_MAX).await {
                    set(url);
                }
            });
        });
        row
    }

    /// Have the user pick a picture, and keep it with the account's others.
    /// The address the account refers to it by.
    async fn pick_picture(&self, account: &str, kind: &str, most: usize) -> Option<String> {
        let path = ask::open_file(
            &self.window,
            t("settings.account.chooseAvatarImage"),
            t("chat.attachments"),
            PICTURES,
        )
        .await?;
        let kept = match ask::read_bytes(&path).await {
            Ok(bytes) if bytes.len() > most => {
                Err(tf("avatar.tooLarge", &[("most", &(most / 1024 / 1024))]))
            }
            Ok(bytes) => match picture_type(&bytes) {
                Some(ext) => self
                    .core
                    .profile
                    .keep_picture(kind, account, &bytes, ext)
                    .map_err(|err| err.to_string()),
                None => Err(t("avatar.wrongType").to_string()),
            },
            Err(err) => Err(err),
        };
        match kept {
            Ok(url) => Some(url),
            Err(err) => {
                self.say_in_front(&because(t("views.imageFailed"), &err));
                None
            }
        }
    }

    pub fn color_row(self: &Rc<Self>, account: &Value) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(t("settings.account.color"))
            .subtitle(t("settings.account.colorHint"))
            .build();
        let current = account["color"].as_str().unwrap_or_default().to_string();
        let button = gtk::ColorDialogButton::new(Some(
            gtk::ColorDialog::builder().with_alpha(false).build(),
        ));
        button.set_valign(gtk::Align::Center);
        button.set_rgba(
            &gdk::RGBA::parse(current.as_str()).unwrap_or(gdk::RGBA::new(0.5, 0.5, 0.5, 1.0)),
        );
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text(t("settings.account.colorNone"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(!current.is_empty())
            .build();
        row.add_suffix(&clear);
        row.add_suffix(&button);
        let set = {
            let (w, id, clear) = (
                Rc::downgrade(self),
                str_of(account, "id"),
                clear.downgrade(),
            );
            Rc::new(move |color: String| {
                let Some(w) = w.upgrade() else { return };
                let params = json!({ "id": id, "color": color });
                if let Some(clear) = clear.upgrade() {
                    clear.set_visible(!color.is_empty());
                }
                glib::spawn_future_local(async move {
                    w.set_account("account.setColor", params).await;
                    w.reload_quiet();
                });
            })
        };
        let picking = set.clone();
        button.connect_rgba_notify(move |button| picking(hex(&button.rgba())));
        clear.connect_clicked(move |_| set(String::new()));
        row
    }

    /// Whether a copy of sent mail is saved to the Sent folder.
    pub fn sent_copy_row(self: &Rc<Self>, account: &Value) -> adw::ComboRow {
        let values = [Value::Null, json!(true), json!(false)];
        let at = values
            .iter()
            .position(|value| *value == account["save_sent_copy"])
            .unwrap_or(0);
        let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
        ask::combo(
            t("settings.account.saveSentCopies"),
            t("settings.account.saveSentCopiesHint"),
            &[
                t("settings.signature.default"),
                t("mcp.always"),
                t("settings.messages.markAsReadNever"),
            ]
            .map(String::from),
            at,
            move |picked| {
                let params = json!({ "id": id, "value": values[picked] });
                let w = w.upgrade();
                async move {
                    match w {
                        Some(w) => w.set_account("account.setSaveSentCopy", params).await,
                        None => false,
                    }
                }
            },
        )
    }

    /// The calendar accepted invitations go in, filled in as the calendars
    /// are read.
    pub fn invite_calendar_row(self: &Rc<Self>, account: &Value) -> adw::ActionRow {
        let slot = adw::ActionRow::builder()
            .title(t("settings.calendar.inviteCalendar"))
            .build();
        let (w, account, row) = (Rc::downgrade(self), account.clone(), slot.downgrade());
        glib::spawn_future_local(async move {
            let Some(w) = w.upgrade() else { return };
            let known = w.core.call("caldav.calendars", json!({})).await;
            let known = known.unwrap_or_default();
            let mut names = vec![t("settings.signature.default").to_string()];
            let mut values = vec![Value::Null];
            let synced = known["calendars"].as_array().into_iter().flatten();
            let mut writable = synced.filter(|calendar| calendar["writable"] == true);
            if w.prefs.local_calendar() || writable.next().is_none() {
                names.push(w.kept_here().to_string());
                values.push(json!(""));
            }
            for calendar in known["calendars"].as_array().into_iter().flatten() {
                if calendar["writable"] == true {
                    names.push(format!(
                        "{} — {}",
                        str_of(calendar, "name"),
                        str_of(calendar, "account_name")
                    ));
                    values.push(calendar["id"].clone());
                }
            }
            let Some(row) = row.upgrade() else { return };
            let model = gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>());
            let at = values
                .iter()
                .position(|value| *value == account["invite_calendar"])
                .unwrap_or(0);
            let choice = gtk::DropDown::builder()
                .model(&model)
                .selected(at as u32)
                .valign(gtk::Align::Center)
                .build();
            let id = str_of(&account, "id");
            let weak = Rc::downgrade(&w);
            choice.connect_selected_notify(move |choice| {
                let Some(w) = weak.upgrade() else { return };
                let params = json!({ "id": id, "value": values[choice.selected() as usize] });
                glib::spawn_future_local(async move {
                    w.set_account("account.setInviteCalendar", params).await;
                });
            });
            row.add_suffix(&choice);
        });
        slot
    }

    // feature: accounts.wallpaper
    pub fn wallpaper_row(self: &Rc<Self>, account: &Value) -> adw::ComboRow {
        let (w, id) = (Rc::downgrade(self), str_of(account, "id"));
        self.wallpaper_choice(
            t("settings.account.chatBackground"),
            &str_of(account, "id"),
            &account["chat_wallpaper"],
            move |wallpaper| {
                let params = json!({ "id": id, "wallpaper": wallpaper });
                let w = w.upgrade();
                async move {
                    match w {
                        Some(w) => w.set_account("account.setChatWallpaper", params).await,
                        None => false,
                    }
                }
            },
        )
    }

    /// The background something has, among Meron's or a picture of the
    /// user's. `set` takes it as Meron stores it, null for none.
    pub fn wallpaper_choice<F: Future<Output = bool> + 'static>(
        self: &Rc<Self>,
        title: &str,
        id: &str,
        current: &Value,
        set: impl Fn(Value) -> F + 'static,
    ) -> adw::ComboRow {
        let mut names = vec![t("wallpaper.plain").to_string()];
        names.extend(WALLPAPERS.iter().map(|(_, name)| name.to_string()));
        let last = names.len();
        // A picture from here can't be put on a server; one it has can stay.
        let had = (self.server().is_some() && current["kind"] == "custom").then(|| current.clone());
        if had.is_some() || self.server().is_none() {
            names.push(t("avatar.yours").to_string());
        }
        let at = match current["kind"].as_str() {
            Some("custom") => last,
            Some("preset") => WALLPAPERS
                .iter()
                .position(|(id, _)| current["presetId"].as_str() == Some(id))
                .map_or(0, |at| at + 1),
            _ => 0,
        };
        let (w, id, set) = (Rc::downgrade(self), id.to_string(), Rc::new(set));
        ask::combo(title, "", &names, at, move |picked| {
            let (w, id, set, had) = (w.upgrade(), id.clone(), set.clone(), had.clone());
            async move {
                let Some(w) = w else { return false };
                let wallpaper = if picked == 0 {
                    Value::Null
                } else if let Some(had) = had.filter(|_| picked == last) {
                    had
                } else if picked == last {
                    match w.pick_picture(&id, "wallpapers", WALLPAPER_MAX).await {
                        Some(url) => json!({ "kind": "custom", "url": url }),
                        None => return false,
                    }
                } else {
                    json!({ "kind": "preset", "presetId": WALLPAPERS[picked - 1].0 })
                };
                set(wallpaper).await
            }
        })
    }

    /// The picture behind an account's conversations, if it has one.
    pub fn wallpaper(&self, account: &str) -> Option<gtk::Picture> {
        self.background(&self.account(account)?["chat_wallpaper"])
    }

    /// The picture of a background, as Meron stores which one was chosen.
    pub fn background(&self, chosen: &Value) -> Option<gtk::Picture> {
        let texture = match chosen["kind"].as_str()? {
            "custom" => self.kept_picture(&str_of(chosen, "url"))?,
            _ => {
                let id = str_of(chosen, "presetId");
                WALLPAPERS.iter().find(|(known, _)| *known == id)?;
                let path = format!("/jp/nonbili/meron/wallpapers/{id}.png");
                // Checked first: a missing resource is a crash.
                gio::resources_get_info(&path, gio::ResourceLookupFlags::NONE).ok()?;
                gdk::Texture::from_resource(&path)
            }
        };
        let picture = gtk::Picture::builder()
            .paintable(&texture)
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .can_target(false)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        picture.add_css_class("wallpaper");
        Some(picture)
    }

    /// Whether the account's conversations open with their own formatting.
    pub fn shows_formatting(&self, account: &str) -> bool {
        self.account(account)
            .and_then(|account| account["conversation_html"].as_bool())
            .unwrap_or(false)
    }

    /// The group of how the account's conversations look.
    pub fn look_group(self: &Rc<Self>, account: &Value) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("shortcuts.threads"))
            .build();
        if !is_feeds(account) {
            group.add(&self.switch_row(
                account,
                t("settings.account.renderHtmlMessages"),
                "",
                "conversation_html",
                "account.setConversationHtml",
                false,
            ));
        }
        if self.core.offers("account.setChatWallpaper") {
            group.add(&self.wallpaper_row(account));
        }
        group
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_known_by_its_bytes() {
        assert_eq!(picture_type(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(picture_type(b"\xff\xd8\xff\xe0"), Some("jpg"));
        assert_eq!(picture_type(b"RIFF0000WEBPVP8 "), Some("webp"));
        assert_eq!(picture_type(b"RIFF0000WAVEfmt "), None);
        assert_eq!(picture_type(b"<svg></svg>"), None);
    }

    #[test]
    fn a_color_is_written_as_the_core_takes_it() {
        assert_eq!(hex(&gdk::RGBA::new(1.0, 0.5, 0.0, 1.0)), "#ff8000");
        assert_eq!(hex(&gdk::RGBA::parse("#0ea5b7").unwrap()), "#0ea5b7");
    }
}
