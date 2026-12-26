//! A conversation's details, as in Meron's side panel: who takes part, each
//! address to copy, and the pictures and files the messages carry, each
//! with a way back to the message it came in.

use crate::compose::{address_name, bare_address, split_addresses};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::RefCell;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;

/// Someone in the conversation, by the name and address they were seen with.
#[derive(Debug, PartialEq)]
pub struct Person {
    pub name: String,
    pub address: String,
    /// Wrote from this side: one's own address.
    pub you: bool,
}

/// Everyone the messages were from or to, each once, in the order they
/// first show up; one's own addresses (`own`, and those one sent from)
/// marked, and last.
pub fn people(messages: &[Value], own: &[String]) -> Vec<Person> {
    let own: Vec<String> = messages
        .iter()
        .filter(|message| message["outgoing"].as_bool().unwrap_or(false))
        .map(|message| text(message, "from_addr"))
        .chain(own.iter().cloned())
        .map(|address| address.trim().to_lowercase())
        .filter(|address| !address.is_empty())
        .collect();
    let mut people: Vec<Person> = Vec::new();
    let mut add = |name: String, address: String| {
        let address = address.trim().to_string();
        if address.is_empty() {
            return;
        }
        let key = address.to_lowercase();
        if let Some(known) = people
            .iter_mut()
            .find(|person| person.address.to_lowercase() == key)
        {
            // A name seen later fills in one that was missing.
            if known.name.eq_ignore_ascii_case(&known.address)
                && !name.trim().is_empty()
                && !name.trim().eq_ignore_ascii_case(&address)
            {
                known.name = name;
            }
            return;
        }
        let name = if name.trim().is_empty() {
            address.clone()
        } else {
            name
        };
        people.push(Person {
            you: own.contains(&key),
            name,
            address,
        });
    };
    for message in messages {
        add(text(message, "from_name"), text(message, "from_addr"));
        for list in ["to", "cc"] {
            for entry in split_addresses(&text(message, list)) {
                add(address_name(&entry), bare_address(&entry));
            }
        }
    }
    // One's own address last, as in Meron.
    people.sort_by_key(|person| person.you);
    people
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

type Save = Rc<dyn Fn(&str, &str)>;
type ToPerson = Rc<dyn Fn(&str, &str)>;
type FileAt = Rc<dyn Fn(&str) -> Pin<Box<dyn Future<Output = Option<PathBuf>>>>>;

/// What the panel does outside itself.
pub struct Actions {
    /// Scrolls to message `id`.
    pub show: Rc<dyn Fn(&str)>,
    /// Saves the file under `key` as `name`.
    pub save: Save,
    /// Where the file under `key` is, once it is on this computer.
    pub file: FileAt,
    /// Says something briefly.
    pub tell: Rc<dyn Fn(&str)>,
    /// Opens the contact with `address`.
    pub contact: Rc<dyn Fn(&str)>,
    /// A new message to `name` at `address`.
    pub write: ToPerson,
    /// The mail with `address`.
    pub messages_with: Rc<dyn Fn(&str)>,
}

/// The panel's content for `messages`.
pub fn panel(subject: &str, messages: &[Value], own: &[String], actions: &Actions) -> gtk::Box {
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 18);
    panel.add_css_class("details-panel");
    let title = gtk::Label::builder()
        .label(subject)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(28)
        .css_classes(["title-4"])
        .build();
    panel.append(&title);

    // People.
    let people = people(messages, own);
    let list = section(&panel, &format!("People ({})", people.len()));
    for person in people {
        list.append(&person_row(&person, actions));
    }

    // Pictures, then the other files.
    let files: Vec<(String, Value)> = messages
        .iter()
        .flat_map(|message| {
            let id = text(message, "id");
            message["attachments"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(move |file| (id.clone(), file))
        })
        .collect();
    let (pictures, others): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|(_, file)| text(file, "mime").starts_with("image/"));

    let media = section(&panel, &format!("Media ({})", pictures.len()));
    if pictures.is_empty() {
        media.append(&small_label(
            "No pictures in this conversation",
            &["dim-label"],
        ));
    } else {
        let grid = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(3)
            .min_children_per_line(3)
            .column_spacing(6)
            .row_spacing(6)
            .homogeneous(true)
            .build();
        for (id, file) in &pictures {
            grid.append(&picture(id, file, actions));
        }
        media.append(&grid);
    }

    let list = section(&panel, &format!("Files ({})", others.len()));
    if others.is_empty() {
        list.append(&small_label(
            "No files in this conversation",
            &["dim-label"],
        ));
    }
    for (id, file) in others {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let name = text(&file, "filename");
        let name = if name.is_empty() {
            "Attachment".to_string()
        } else {
            name
        };
        let size = glib::format_size(file["size"].as_u64().unwrap_or(0));
        let key = text(&file, "key");
        let save = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("mail-attachment-symbolic")
                    .label(format!("{name} · {size}"))
                    .can_shrink(true)
                    .halign(gtk::Align::Start)
                    .build(),
            )
            .tooltip_text(format!("Save {name}…"))
            .hexpand(true)
            .build();
        save.add_css_class("flat");
        save.set_sensitive(!key.is_empty());
        let saving = actions.save.clone();
        save.connect_clicked(move |_| saving(&key, &name));
        row.append(&save);
        row.append(&show_button(&id, actions));
        list.append(&row);
    }
    panel
}

/// Someone, as in Meron: their contact a click away, a new message to them
/// at hand while pointing at them, and the rest on right click.
fn person_row(person: &Person, actions: &Actions) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("person-row");
    row.append(&adw::Avatar::new(32, Some(&person.name), true));
    let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
    names.set_hexpand(true);
    names.set_valign(gtk::Align::Center);
    let first = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    first.append(&small_label(&person.name, &[]));
    if person.you {
        first.append(&small_label("You", &["you-badge"]));
    }
    names.append(&first);
    // The address, with a button to copy it while pointing at the person.
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.set_tooltip_text(Some("Copy Email Address"));
    copy.add_css_class("flat");
    copy.add_css_class("copy-address");
    copy.add_css_class("on-hover");
    copy.set_valign(gtk::Align::Center);
    let (address, tell) = (person.address.clone(), actions.tell.clone());
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&address);
        tell("Address copied");
    });
    // Always its own line, as in Meron, even when it is all there is.
    let second = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    second.append(&small_label(&person.address, &["caption", "dim-label"]));
    second.append(&copy);
    names.append(&second);
    row.append(&names);

    let contact = icon_button("avatar-default-symbolic", "Open Contact");
    let (address, open) = (person.address.clone(), actions.contact.clone());
    contact.connect_clicked(move |_| open(&address));
    row.append(&contact);
    let write = icon_button(
        "document-edit-symbolic",
        &format!("New Message to {}", person.address),
    );
    write.add_css_class("on-hover");
    let (name, address, writing) = (
        person.name.clone(),
        person.address.clone(),
        actions.write.clone(),
    );
    write.connect_clicked(move |_| writing(&name, &address));
    row.append(&write);

    // Right click: the contact, the mail with them, the address to copy.
    let menu_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let menu = gtk::Popover::builder()
        .child(&menu_box)
        .has_arrow(false)
        .build();
    menu.set_parent(&row);
    let item = |icon: &str, text: &str| {
        let button = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name(icon)
                    .label(text)
                    .halign(gtk::Align::Start)
                    .build(),
            )
            .build();
        button.add_css_class("flat");
        menu_box.append(&button);
        button
    };
    let open_item = item("avatar-default-symbolic", "Open Contact");
    let (address, open, closing) = (
        person.address.clone(),
        actions.contact.clone(),
        menu.downgrade(),
    );
    open_item.connect_clicked(move |_| {
        if let Some(closing) = closing.upgrade() {
            closing.popdown();
        }
        open(&address);
    });
    let with_item = item(
        "system-search-symbolic",
        &format!("View Messages with {}", person.name),
    );
    let (address, finding, closing) = (
        person.address.clone(),
        actions.messages_with.clone(),
        menu.downgrade(),
    );
    with_item.connect_clicked(move |_| {
        if let Some(closing) = closing.upgrade() {
            closing.popdown();
        }
        finding(&address);
    });
    let copy_item = item("edit-copy-symbolic", "Copy Email Address");
    let (address, tell, closing) = (
        person.address.clone(),
        actions.tell.clone(),
        menu.downgrade(),
    );
    copy_item.connect_clicked(move |button| {
        if let Some(closing) = closing.upgrade() {
            closing.popdown();
        }
        button.clipboard().set_text(&address);
        tell("Address copied");
    });
    let click = gtk::GestureClick::builder().button(3).build();
    let shown = menu.downgrade();
    click.connect_pressed(move |_, _, x, y| {
        let Some(shown) = shown.upgrade() else {
            return;
        };
        shown.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        shown.popup();
    });
    row.add_controller(click);
    // The popover goes with the row.
    let menu = menu.downgrade();
    row.connect_destroy(move |_| {
        if let Some(menu) = menu.upgrade() {
            menu.unparent();
        }
    });
    row
}

/// A picture file no larger than `size` pixels each way. To be read off the
/// main thread.
pub fn thumbnail(path: &std::path::Path, size: i32) -> Option<gtk::gdk::Texture> {
    if !path.exists() {
        return None;
    }
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, size, size, true).ok()?;
    let format = if pixbuf.has_alpha() {
        gtk::gdk::MemoryFormat::R8g8b8a8
    } else {
        gtk::gdk::MemoryFormat::R8g8b8
    };
    let texture = gtk::gdk::MemoryTexture::new(
        pixbuf.width(),
        pixbuf.height(),
        format,
        &pixbuf.read_pixel_bytes(),
        pixbuf.rowstride() as usize,
    );
    Some(texture.upcast())
}

/// A picture's thumbnail: opens it in its app, with the way back to its
/// message beside it.
fn picture(id: &str, file: &Value, actions: &Actions) -> gtk::Widget {
    let key = text(file, "key");
    let name = text(file, "filename");
    let path = (actions.file)(&key);
    let launching: Rc<RefCell<Option<std::path::PathBuf>>> = Rc::default();
    let found = launching.clone();
    let tile = gtk::Overlay::new();
    // A placeholder until the thumbnail is read, off the main thread, so a
    // conversation of large photos does not hold up the panel.
    let shown = gtk::Stack::new();
    shown.add_named(
        &gtk::Image::from_icon_name("image-x-generic-symbolic"),
        Some("waiting"),
    );
    shown.set_size_request(80, 80);
    let open = gtk::Button::builder()
        .child(&shown)
        .tooltip_text(&name)
        .sensitive(false)
        .build();
    open.add_css_class("flat");
    open.add_css_class("details-picture");
    open.connect_clicked(move |button| {
        let Some(path) = launching.borrow().clone() else {
            return;
        };
        let window = button.root().and_downcast::<gtk::Window>();
        gtk::FileLauncher::new(Some(&gio::File::for_path(path))).launch(
            window.as_ref(),
            gio::Cancellable::NONE,
            |_| {},
        );
    });
    let (stack, button) = (shown.downgrade(), open.downgrade());
    glib::spawn_future_local(async move {
        let loaded = match path.await {
            Some(path) => {
                found.replace(Some(path.clone()));
                // Twice the tile, for scaled displays.
                let loaded = gio::spawn_blocking(move || thumbnail(&path, 160));
                loaded.await.ok().flatten()
            }
            None => None,
        };
        let (Some(stack), Some(button)) = (stack.upgrade(), button.upgrade()) else {
            return;
        };
        let child: gtk::Widget = match loaded {
            Some(texture) => {
                button.set_sensitive(true);
                gtk::Picture::builder()
                    .paintable(&texture)
                    .content_fit(gtk::ContentFit::Cover)
                    .can_shrink(true)
                    .build()
                    .upcast()
            }
            None => gtk::Image::from_icon_name("image-missing-symbolic").upcast(),
        };
        stack.add_named(&child, Some("shown"));
        stack.set_visible_child(&child);
    });
    tile.set_child(Some(&open));
    let back = show_button(id, actions);
    back.set_halign(gtk::Align::End);
    back.set_valign(gtk::Align::End);
    back.add_css_class("osd");
    tile.add_overlay(&back);
    tile.upcast()
}

fn show_button(id: &str, actions: &Actions) -> gtk::Button {
    let button = icon_button("find-location-symbolic", "Show in Conversation");
    let (id, show) = (id.to_string(), actions.show.clone());
    button.connect_clicked(move |_| show(&id));
    button
}

fn section(panel: &gtk::Box, heading: &str) -> gtk::Box {
    let section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    section.append(&small_label(heading, &["heading"]));
    panel.append(&section);
    section
}

fn small_label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(28)
        .css_classes(
            classes
                .iter()
                .map(|class| class.to_string())
                .collect::<Vec<_>>(),
        )
        .build()
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.set_valign(gtk::Align::Center);
    button
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_blank_name_seen_later_keeps_the_address() {
        let messages = [
            json!({ "from_name": "Alice", "from_addr": "alice@a.test", "to": "bob@a.test" }),
            json!({ "from_name": " ", "from_addr": "bob@a.test", "to": "alice@a.test" }),
            json!({ "from_name": "Bob", "from_addr": "Bob@a.test", "to": "alice@a.test" }),
        ];
        assert_eq!(people(&messages, &[])[1].name, "Bob");
        let messages = [
            json!({ "from_name": "Alice", "from_addr": "alice@a.test", "to": "bob@a.test" }),
            json!({ "from_name": "", "from_addr": "bob@a.test", "to": "alice@a.test" }),
        ];
        assert_eq!(people(&messages, &[])[1].name, "bob@a.test");
    }

    #[test]
    fn ones_account_is_marked_without_having_written() {
        let messages = [
            json!({ "from_name": "Bob", "from_addr": "bob@a.test", "to": "Alice <Alice@a.test>" }),
        ];
        let people = people(&messages, &["alice@a.test".to_string()]);
        assert!(!people[0].you);
        assert!(people[1].you);
    }

    #[test]
    fn everyone_once_and_oneself_last() {
        let messages = [
            json!({ "from_name": "Bob", "from_addr": "bob@a.test", "to": "Alice <alice@a.test>, Dana Kim <dana@a.test>", "cc": "carl@a.test" }),
            json!({ "outgoing": true, "from_name": "Alice", "from_addr": "alice@a.test", "to": "BOB@a.test", "cc": "Carl Weber <carl@a.test>" }),
        ];
        let people = people(&messages, &[]);
        let shown: Vec<(&str, &str, bool)> = people
            .iter()
            .map(|person| (person.name.as_str(), person.address.as_str(), person.you))
            .collect();
        assert_eq!(
            shown,
            [
                ("Bob", "bob@a.test", false),
                ("Dana Kim", "dana@a.test", false),
                ("Carl Weber", "carl@a.test", false),
                ("Alice", "alice@a.test", true),
            ]
        );
    }
}
