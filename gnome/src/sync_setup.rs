//! Setting up device sync: starting a group in a folder or on a WebDAV
//! server, joining one with the code another device shows, and showing that
//! code, as in Meron.

use super::keys::copy_button;
use super::settings::SettingsDialog;
use super::sync::error_text;
use super::{Window, feeds, str_of};
use adw::prelude::*;
use base64::Engine as _;
use gtk::glib;
use qrcode::{Color, QrCode};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Where a join code says the group is kept.
#[derive(Debug, PartialEq)]
enum Place {
    Folder,
    WebDav {
        url: String,
        username: String,
        /// Whether the code brings the password along.
        password: bool,
    },
}

/// What a join code says about its place; None while it isn't whole. The
/// core checks it on joining.
fn place_of(code: &str) -> Option<Place> {
    let code = code.strip_prefix("meron1-")?.trim_end_matches('=');
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(code)
        .ok()?;
    let payload: Value = serde_json::from_slice(&bytes).ok()?;
    let location = &payload["location"];
    match location["type"].as_str()? {
        "folder" => Some(Place::Folder),
        "webdav" => Some(Place::WebDav {
            url: location["url"].as_str()?.to_string(),
            username: location["username"].as_str()?.to_string(),
            password: !str_of(&payload, "password").is_empty(),
        }),
        _ => None,
    }
}

/// A code as pasted, perhaps from a message that broke its lines.
fn tidy(code: &str) -> String {
    code.split_whitespace().collect()
}

/// Minutes and seconds left.
fn left(ms: u64) -> String {
    let seconds = ms.div_ceil(1000);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// `text` as a QR code that `says` what it is, dark on white in dark mode too, for cameras.
pub fn qr_code(text: &str, says: &str) -> Option<gtk::DrawingArea> {
    const QUIET: usize = 4;
    let code = QrCode::new(text).ok()?;
    let (width, cells) = (code.width(), code.to_colors());
    let across = width + 2 * QUIET;
    // Whole pixels per module, large enough for a phone to read.
    let size = (across * 280usize.div_ceil(across).max(2)) as i32;
    let area = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .halign(gtk::Align::Center)
        .build();
    area.update_property(&[gtk::accessible::Property::Label(says)]);
    area.set_draw_func(move |_, cairo, w, h| {
        let module = f64::from(w.min(h)) / across as f64;
        cairo.set_antialias(gtk::cairo::Antialias::None);
        cairo.set_source_rgb(1.0, 1.0, 1.0);
        let _ = cairo.paint();
        cairo.set_source_rgb(0.0, 0.0, 0.0);
        for (at, _) in cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| **cell == Color::Dark)
        {
            let (x, y) = ((at % width + QUIET) as f64, (at / width + QUIET) as f64);
            cairo.rectangle(x * module, y * module, module, module);
        }
        let _ = cairo.fill();
    });
    Some(area)
}

impl Window {
    /// Start a sync group on this computer, or `join` one; `then` once done.
    pub fn set_up_sync(
        self: &Rc<Self>,
        over: &SettingsDialog,
        join: bool,
        then: impl Fn() + 'static,
    ) {
        let code = adw::EntryRow::builder().title("Join Code").build();
        let coded = adw::PreferencesGroup::builder()
            .description("On a device that syncs already, choose Add a Device in its sync settings")
            .visible(join)
            .build();
        coded.add(&code);

        let host = glib::host_name();
        let name = adw::EntryRow::builder()
            .title("Name of This Device")
            .text(match host.as_str() {
                "" | "localhost" => "Computer",
                host => host,
            })
            .build();
        let about = adw::PreferencesGroup::new();
        about.add(&name);

        let kind = adw::ComboRow::builder()
            .title("Keep It In")
            .model(&gtk::StringList::new(&["A Folder", "A WebDAV Server"]))
            .build();
        let folder = adw::ActionRow::builder()
            .title("Folder")
            .subtitle(if join {
                "The one your other device uses"
            } else {
                "One that something else syncs between your devices"
            })
            .use_markup(false)
            .activatable(true)
            .build();
        folder.add_suffix(&gtk::Image::from_icon_name("folder-open-symbolic"));
        let picked: Rc<RefCell<String>> = Rc::default();
        let url = adw::EntryRow::builder()
            .title("WebDAV Address")
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let user = adw::EntryRow::builder().title("Username").build();
        let password = adw::PasswordEntryRow::builder().title("Password").build();
        let direct = adw::SwitchRow::builder()
            .title("Connect Directly")
            .subtitle("Without the app's proxy")
            .build();
        let place = adw::PreferencesGroup::new();
        for row in [
            kind.upcast_ref::<gtk::Widget>(),
            folder.upcast_ref(),
            url.upcast_ref(),
            user.upcast_ref(),
            password.upcast_ref(),
            direct.upcast_ref(),
        ] {
            place.add(row);
        }

        let (w, fields) = (
            self.clone(),
            (
                code.clone(),
                name.clone(),
                kind.clone(),
                picked.clone(),
                url.clone(),
                user.clone(),
                password.clone(),
                direct.clone(),
            ),
        );
        let then = Rc::new(then);
        let (form, done) = feeds::form(
            if join {
                "Join Another Device"
            } else {
                "Start Syncing"
            },
            if join { "Join" } else { "Start" },
            &[&coded, &about, &place],
            move || {
                let (code, name, kind, picked, url, user, password, direct) = &fields;
                let mut params = json!({ "device_name": name.text().trim() });
                if kind.selected() == 0 {
                    params["folder_path"] = json!(*picked.borrow());
                } else {
                    params["webdav"] = json!({
                        "url": url.text().trim(),
                        "username": user.text().trim(),
                        "password": password.text().as_str(),
                        "proxy": if direct.is_active() { "direct" } else { "global" },
                    });
                }
                if join {
                    params["join_code"] = json!(tidy(&code.text()));
                }
                let (w, then) = (w.clone(), then.clone());
                async move {
                    let method = if join { "sync.join" } else { "sync.enable" };
                    // What the group has may come in before the answer.
                    w.syncing.joining.set(join);
                    match w.core.call(method, params).await {
                        Ok(_) => {
                            then();
                            Ok(())
                        }
                        Err(err) => {
                            w.syncing.joining.set(false);
                            Err(error_text(&err, None))
                        }
                    }
                }
            },
        );

        let with_password = Rc::new(Cell::new(false));
        let ready = {
            // The rows run this themselves: held here, they and the password
            // typed would outlive the form.
            let (code, name, kind, picked) = (
                code.downgrade(),
                name.downgrade(),
                kind.downgrade(),
                picked.clone(),
            );
            let (folder, url, user, password, direct) = (
                folder.downgrade(),
                url.downgrade(),
                user.downgrade(),
                password.downgrade(),
                direct.downgrade(),
            );
            let (done, with_password) = (done.downgrade(), with_password.clone());
            Rc::new(move || {
                let (Some(code), Some(name), Some(kind), Some(folder)) = (
                    code.upgrade(),
                    name.upgrade(),
                    kind.upgrade(),
                    folder.upgrade(),
                ) else {
                    return;
                };
                let (Some(url), Some(user), Some(password), Some(direct)) = (
                    url.upgrade(),
                    user.upgrade(),
                    password.upgrade(),
                    direct.upgrade(),
                ) else {
                    return;
                };
                let webdav = kind.selected() == 1;
                let given = with_password.get();
                folder.set_visible(!webdav);
                for row in [url.upcast_ref::<gtk::Widget>(), user.upcast_ref()] {
                    row.set_visible(webdav);
                    // The password in the code goes nowhere else.
                    row.set_sensitive(!given);
                }
                password.set_visible(webdav && !given);
                direct.set_visible(webdav);
                let filled = |row: &adw::EntryRow| !row.text().trim().is_empty();
                let there = if webdav {
                    filled(&url) && filled(&user) && (given || !password.text().is_empty())
                } else {
                    !picked.borrow().is_empty()
                };
                if let Some(done) = done.upgrade() {
                    done.set_sensitive(there && filled(&name) && (!join || filled(&code)));
                }
            })
        };
        ready();
        for row in [&name, &url, &user, password.upcast_ref()] {
            let ready = ready.clone();
            row.connect_changed(move |_| ready());
        }
        let on_kind = ready.clone();
        kind.connect_selected_notify(move |_| on_kind());
        // The code knows where the group is.
        let (on_code, sort, address, login) =
            (ready.clone(), kind.clone(), url.clone(), user.clone());
        code.connect_changed(move |code| {
            let known = place_of(&tidy(&code.text()));
            with_password.set(matches!(known, Some(Place::WebDav { password: true, .. })));
            match known {
                Some(Place::Folder) => sort.set_selected(0),
                Some(Place::WebDav { url, username, .. }) => {
                    sort.set_selected(1);
                    address.set_text(&url);
                    login.set_text(&username);
                }
                None => {}
            }
            on_code();
        });
        let window = self.window.clone();
        folder.connect_activated(move |row| {
            let (row, window, picked, ready) =
                (row.clone(), window.clone(), picked.clone(), ready.clone());
            glib::spawn_future_local(async move {
                let dialog = gtk::FileDialog::builder()
                    .title("Choose Sync Folder")
                    .modal(true)
                    .build();
                if let Ok(folder) = dialog.select_folder_future(Some(&window)).await
                    && let Some(path) = folder.path()
                {
                    let path = path.to_string_lossy().to_string();
                    row.set_subtitle(&path);
                    picked.replace(path);
                    ready();
                }
            });
        });
        // Enter goes on from any field of one line.
        for row in [&code, &name, &url, &user, password.upcast_ref()] {
            let done = done.downgrade();
            row.connect_entry_activated(move |_| {
                if let Some(done) = done.upgrade().filter(|done| done.is_sensitive()) {
                    done.emit_clicked();
                }
            });
        }
        // Room for a WebDAV server's fields, which come and go.
        form.set_content_height(if join { 640 } else { 520 });
        form.present(Some(over.as_dialog()));
        if join {
            code.grab_focus();
        }
    }

    /// Show the code another device joins with.
    pub fn invite_device(self: &Rc<Self>, webdav: bool) {
        let intro = gtk::Label::builder()
            .label(if webdav {
                "On your other device, choose to join in Meron's sync settings, then scan this or \
                 paste the code."
            } else {
                "On your other device, choose to join in Meron's sync settings, then scan this or \
                 paste the code, and choose the same synced folder there."
            })
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let picture = adw::Bin::new();
        let expiry = gtk::Label::builder()
            .css_classes(["dim-label", "numeric"])
            .build();
        let code_row = adw::ActionRow::builder()
            .title("Join Code")
            .use_markup(false)
            .subtitle_lines(1)
            .css_classes(["property"])
            .build();
        let again = adw::ButtonRow::builder()
            .title("Make a New Code")
            .visible(false)
            .build();
        let with_password = adw::SwitchRow::builder()
            .title("Include the WebDAV Password")
            .subtitle("Whoever sees the code then has your WebDAV password")
            .visible(webdav)
            .build();
        let rows = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        rows.append(&with_password);
        rows.append(&code_row);
        rows.append(&again);
        let keep = gtk::Label::builder()
            .label("Keep Meron open here until the other device is done joining.")
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["dim-label", "caption"])
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(6)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        for part in [
            intro.upcast_ref::<gtk::Widget>(),
            picture.upcast_ref(),
            expiry.upcast_ref(),
            rows.upcast_ref(),
            keep.upcast_ref(),
        ] {
            content.append(part);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&content)
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&scroll));
        let dialog = adw::Dialog::builder()
            .title("Add a Device")
            .content_width(420)
            // The code comes in later: room for it from the start.
            .content_height(if webdav { 690 } else { 620 })
            .child(&view)
            .build();

        let expires = Rc::new(Cell::new(0u64));
        let copy: Rc<RefCell<Option<gtk::Button>>> = Rc::default();
        let asked = Rc::new(Cell::new(0u32));
        let load = {
            let w = Rc::downgrade(self);
            let (picture, expiry, code_row) = (
                picture.downgrade(),
                expiry.downgrade(),
                code_row.downgrade(),
            );
            let (again, with_password) = (again.downgrade(), with_password.downgrade());
            let expires = expires.clone();
            Rc::new(move || {
                let (Some(w), Some(with_password)) = (w.upgrade(), with_password.upgrade()) else {
                    return;
                };
                let turn = asked.get() + 1;
                asked.set(turn);
                let (picture, expiry, code_row, again) = (
                    picture.clone(),
                    expiry.clone(),
                    code_row.clone(),
                    again.clone(),
                );
                let (expires, asked, copy) = (expires.clone(), asked.clone(), copy.clone());
                expires.set(0);
                let params = json!({ "include_password": with_password.is_active() });
                glib::spawn_future_local(async move {
                    let invite = w.core.call("sync.invite", params).await;
                    let (Some(picture), Some(expiry), Some(code_row), Some(again)) = (
                        picture.upgrade(),
                        expiry.upgrade(),
                        code_row.upgrade(),
                        again.upgrade(),
                    ) else {
                        return;
                    };
                    if asked.get() != turn {
                        return;
                    }
                    if let Some(old) = copy.take() {
                        code_row.remove(&old);
                    }
                    let invite = match invite {
                        Ok(invite) => invite,
                        Err(err) => {
                            picture.set_child(None::<&gtk::Widget>);
                            code_row.set_visible(false);
                            again.set_visible(true);
                            expiry.set_label(&error_text(&err, None));
                            return;
                        }
                    };
                    let code = str_of(&invite, "join_code");
                    picture.set_child(qr_code(&code, "Join code as a QR code").as_ref());
                    picture.set_opacity(1.0);
                    code_row.set_visible(true);
                    code_row.set_subtitle(&code);
                    let button = copy_button(&code, "Copy Join Code");
                    code_row.add_suffix(&button);
                    copy.replace(Some(button));
                    again.set_visible(false);
                    expires.set(invite["expires_ms"].as_u64().unwrap_or(0));
                    expiry.set_label(&remaining(expires.get()));
                });
            })
        };
        load();
        let on_switch = load.clone();
        with_password.connect_active_notify(move |_| on_switch());
        again.connect_activated(move |_| load());
        let (picture, expiry, again) = (picture.downgrade(), expiry.downgrade(), again.downgrade());
        glib::timeout_add_seconds_local(1, move || {
            let (Some(picture), Some(expiry), Some(again)) =
                (picture.upgrade(), expiry.upgrade(), again.upgrade())
            else {
                return glib::ControlFlow::Break;
            };
            if expires.get() > 0 {
                expiry.set_label(&remaining(expires.get()));
                let over = expires.get() <= now();
                again.set_visible(over);
                picture.set_opacity(if over { 0.2 } else { 1.0 });
            }
            glib::ControlFlow::Continue
        });
        self.syncing.inviting.replace(Some(dialog.clone()));
        let w = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(w) = w.upgrade() {
                w.syncing.inviting.take();
            }
        });
        dialog.present(Some(&self.front()));
    }
}

fn now() -> u64 {
    (glib::real_time() / 1000) as u64
}

fn remaining(expires: u64) -> String {
    match expires.saturating_sub(now()) {
        0 => "This code has expired".into(),
        ms => format!("Expires in {}", left(ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(payload: Value) -> String {
        let bytes = payload.to_string();
        let text = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        format!("meron1-{text}")
    }

    #[test]
    fn a_join_code_says_where_the_group_is() {
        let folder = code(json!({ "location": { "type": "folder" } }));
        assert_eq!(place_of(&folder), Some(Place::Folder));
        let location =
            json!({ "type": "webdav", "url": "https://dav.example.org/m", "username": "alice" });
        let place = |password: bool| {
            Some(Place::WebDav {
                url: "https://dav.example.org/m".into(),
                username: "alice".into(),
                password,
            })
        };
        assert_eq!(
            place_of(&code(json!({ "location": location }))),
            place(false)
        );
        let with = code(json!({ "location": location, "password": "x" }));
        assert_eq!(place_of(&with), place(true));
        assert_eq!(place_of(&with[..with.len() - 7]), None);
        assert_eq!(place_of("meron1-"), None);
        assert_eq!(place_of("hello"), None);
    }

    #[test]
    fn a_broken_up_code_is_put_together() {
        assert_eq!(tidy(" meron1-ab\n cd \n"), "meron1-abcd");
    }

    #[test]
    fn time_left_is_in_minutes_and_seconds() {
        assert_eq!(left(599_001), "10:00");
        assert_eq!(left(61_000), "1:01");
        assert_eq!(left(1), "0:01");
    }
}
