//! The small questions the app asks: whether to go on, what to call
//! something, and which file. Each waits for its answer.

use super::Window;
use super::i18n::t;
use super::menus::{self, Item};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The largest file read whole: a backup or an address book, not a disk image.
const MAX_READ: u64 = 64 * 1024 * 1024;

/// Whether to go on with `action`. Red when it can't be taken back.
pub async fn confirm(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    body: &str,
    action: &str,
    destructive: bool,
) -> bool {
    let ask = adw::AlertDialog::new(Some(title), (!body.is_empty()).then_some(body));
    ask.add_responses(&[("cancel", t("buttons.cancel")), ("go", action)]);
    ask.set_response_appearance(
        "go",
        if destructive {
            adw::ResponseAppearance::Destructive
        } else {
            adw::ResponseAppearance::Suggested
        },
    );
    ask.set_close_response("cancel");
    ask.choose_future(Some(parent)).await == "go"
}

/// Say what is too long, or matters too much, to pass by as a toast.
pub fn tell(parent: &impl IsA<gtk::Widget>, title: &str, body: &str) {
    let told = adw::AlertDialog::new(Some(title), Some(body));
    told.add_response("close", t("buttons.close"));
    told.present(Some(parent));
}

/// One line of text, starting from `old`. None when canceled or left empty.
pub async fn text(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    hint: &str,
    placeholder: &str,
    old: &str,
    action: &str,
) -> Option<String> {
    let entry = gtk::Entry::builder()
        .text(old)
        .placeholder_text(placeholder)
        .activates_default(true)
        .build();
    let filled = |text: &str| !text.trim().is_empty();
    let answer = with_field(parent, title, hint, &entry, action, filled).await?;
    Some(answer.trim().to_string()).filter(|text| !text.is_empty())
}

/// A password or a passphrase, just as typed: a space at its end is part of
/// it. None when canceled; empty only if `optional`.
pub async fn secret(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    hint: &str,
    placeholder: &str,
    action: &str,
    optional: bool,
) -> Option<String> {
    let entry = gtk::PasswordEntry::builder()
        .placeholder_text(placeholder)
        .show_peek_icon(true)
        .activates_default(true)
        .build();
    let filled = move |text: &str| optional || !text.is_empty();
    with_field(parent, title, hint, &entry, action, filled).await
}

/// What was typed in `entry`, once `filled` lets it be given.
async fn with_field(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    hint: &str,
    entry: &(impl IsA<gtk::Editable> + IsA<gtk::Widget>),
    action: &str,
    filled: impl Fn(&str) -> bool + 'static,
) -> Option<String> {
    let ask = adw::AlertDialog::new(Some(title), (!hint.is_empty()).then_some(hint));
    ask.set_extra_child(Some(entry));
    ask.add_responses(&[("cancel", t("buttons.cancel")), ("done", action)]);
    ask.set_response_appearance("done", adw::ResponseAppearance::Suggested);
    ask.set_default_response(Some("done"));
    ask.set_close_response("cancel");
    ask.set_response_enabled("done", filled(&entry.text()));
    let asking = ask.downgrade();
    entry.connect_changed(move |entry| {
        if let Some(ask) = asking.upgrade() {
            ask.set_response_enabled("done", filled(&entry.text()));
        }
    });
    ask.set_focus(Some(entry));
    let done = ask.choose_future(Some(parent)).await == "done";
    done.then(|| entry.text().to_string())
}

/// One of `names`, starting at `at`. None when canceled.
pub async fn choose(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    hint: &str,
    names: &[String],
    at: Option<usize>,
    action: &str,
) -> Option<usize> {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let ask = adw::AlertDialog::new(Some(title), (!hint.is_empty()).then_some(hint));
    let picked = Rc::new(Cell::new(at));
    let mut first: Option<gtk::CheckButton> = None;
    for (index, name) in names.iter().enumerate() {
        let check = gtk::CheckButton::builder()
            .active(at == Some(index))
            .valign(gtk::Align::Center)
            .build();
        check.set_group(first.as_ref());
        let row = adw::ActionRow::builder()
            .title(name)
            .use_markup(false)
            .activatable_widget(&check)
            .build();
        row.add_prefix(&check);
        list.append(&row);
        let (asking, picked) = (ask.downgrade(), picked.clone());
        check.connect_toggled(move |check| {
            if check.is_active() {
                picked.set(Some(index));
                if let Some(ask) = asking.upgrade() {
                    ask.set_response_enabled("done", true);
                }
            }
        });
        first.get_or_insert(check);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
        .child(&list)
        .build();
    ask.set_extra_child(Some(&scroll));
    ask.add_responses(&[("cancel", t("buttons.cancel")), ("done", action)]);
    ask.set_response_appearance("done", adw::ResponseAppearance::Suggested);
    ask.set_default_response(Some("done"));
    ask.set_close_response("cancel");
    ask.set_response_enabled("done", at.is_some());
    let done = ask.choose_future(Some(parent)).await == "done";
    picked.get().filter(|_| done)
}

/// A row to choose among `names`, starting at `at`. `run` hears which was
/// picked and says whether it holds: if not, the row goes back to the one
/// before.
pub fn combo<F: Future<Output = bool> + 'static>(
    title: &str,
    subtitle: &str,
    names: &[String],
    at: usize,
    run: impl Fn(usize) -> F + 'static,
) -> adw::ComboRow {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .subtitle(subtitle)
        .model(&gtk::StringList::new(&names))
        .selected(at as u32)
        .build();
    let shown = row.downgrade();
    let pick = picker(at as u32, run, move |at| {
        if let Some(row) = shown.upgrade() {
            row.set_selected(at);
        }
    });
    row.connect_selected_notify(move |row| pick(row.selected()));
    row
}

/// What a row calls with each pick. `run` hears one pick at a time, and after
/// it the latest made meanwhile, so what is saved last is what the row shows.
/// When a pick doesn't hold, `show` puts the row back to the one that did.
fn picker<F: Future<Output = bool> + 'static>(
    at: u32,
    run: impl Fn(usize) -> F + 'static,
    show: impl Fn(u32) + 'static,
) -> impl Fn(u32) + 'static {
    let (kept, wanted) = (Rc::new(Cell::new(at)), Rc::new(Cell::new(at)));
    let saving = Rc::new(Cell::new(false));
    let act = Rc::new((run, show));
    move |picked| {
        if picked == gtk::INVALID_LIST_POSITION {
            return;
        }
        wanted.set(picked);
        if picked == kept.get() || saving.replace(true) {
            return;
        }
        let (kept, wanted, saving) = (kept.clone(), wanted.clone(), saving.clone());
        let act = act.clone();
        glib::spawn_future_local(async move {
            let (run, show) = &*act;
            while wanted.get() != kept.get() {
                let next = wanted.get();
                if run(next as usize).await {
                    kept.set(next);
                } else if wanted.get() == next {
                    wanted.set(kept.get());
                    show(kept.get());
                }
            }
            saving.set(false);
        });
    }
}

/// A row with a button for each of `names` side by side, as Meron shows a
/// setting with few choices; `at` starts pressed. `run` hears which was
/// picked and says whether it holds: if not, the one before is pressed
/// again. The buttons go below the title in a narrow dialog. They are given
/// back too, for a row that changes with them.
pub fn toggles<F: Future<Output = bool> + 'static>(
    title: &str,
    subtitle: &str,
    names: &[String],
    at: usize,
    run: impl Fn(usize) -> F + 'static,
) -> (adw::ActionRow, adw::ToggleGroup) {
    let group = adw::ToggleGroup::builder()
        .valign(gtk::Align::Center)
        .can_shrink(false)
        .build();
    for name in names {
        group.add(adw::Toggle::builder().label(name).build());
    }
    group.set_active(at as u32);
    group
        .upcast_ref::<gtk::Widget>()
        .update_property(&[gtk::accessible::Property::Label(title)]);
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    row.add_suffix(&group);
    stack_when_narrow(&row, &group);
    let shown = group.downgrade();
    let pick = picker(at as u32, run, move |at| {
        if let Some(group) = shown.upgrade() {
            group.set_active(at);
        }
    });
    group.connect_active_notify(move |group| pick(group.active()));
    (row, group)
}

/// Puts `group` below the title of its `row` while the dialog around them is
/// narrow enough for one of its breakpoints. There its names may be cut short,
/// if they still don't fit.
fn stack_when_narrow(row: &adw::ActionRow, group: &adw::ToggleGroup) {
    let group = group.downgrade();
    // The row also hears this when it is moved, as when the panes collapse.
    let bound = Cell::new(false);
    row.connect_root_notify(move |row| {
        if bound.get() {
            return;
        }
        let (Some(group), Some(dialog)) = (
            group.upgrade(),
            row.ancestor(adw::Dialog::static_type())
                .and_downcast::<adw::Dialog>(),
        ) else {
            return;
        };
        bound.set(true);
        dialog
            .bind_property("current-breakpoint", &group, "can-shrink")
            .transform_to(|_, at: Option<adw::Breakpoint>| Some(at.is_some()))
            .sync_create()
            .build();
        dialog
            .bind_property("current-breakpoint", &group, "halign")
            .transform_to(|_, at: Option<adw::Breakpoint>| {
                Some(match at {
                    Some(_) => gtk::Align::Start,
                    None => gtk::Align::Fill,
                })
            })
            .sync_create()
            .build();
        dialog
            .bind_property("current-breakpoint", &group, "margin-bottom")
            .transform_to(|_, at: Option<adw::Breakpoint>| Some(if at.is_some() { 12 } else { 0 }))
            .sync_create()
            .build();
        // The box the row keeps its title and its suffixes in.
        if let Some(content) = row.child().and_downcast::<gtk::Box>() {
            dialog
                .bind_property("current-breakpoint", &content, "orientation")
                .transform_to(|_, at: Option<adw::Breakpoint>| {
                    Some(match at {
                        Some(_) => gtk::Orientation::Vertical,
                        None => gtk::Orientation::Horizontal,
                    })
                })
                .sync_create()
                .build();
        }
    });
}

/// A passphrase typed twice, for a file nothing opens without it.
pub async fn new_passphrase(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    hint: &str,
    action: &str,
) -> Option<String> {
    let field = |placeholder: &str| {
        gtk::PasswordEntry::builder()
            .placeholder_text(placeholder)
            .show_peek_icon(true)
            .activates_default(true)
            .build()
    };
    let (first, again) = (
        field(t("crypto.enable.passphrase")),
        field(t("settings.backup.passphraseConfirm")),
    );
    let fields = gtk::Box::new(gtk::Orientation::Vertical, 6);
    fields.append(&first);
    fields.append(&again);
    let ask = adw::AlertDialog::new(Some(title), Some(hint));
    ask.set_extra_child(Some(&fields));
    ask.add_responses(&[("cancel", t("buttons.cancel")), ("done", action)]);
    ask.set_response_appearance("done", adw::ResponseAppearance::Suggested);
    ask.set_default_response(Some("done"));
    ask.set_close_response("cancel");
    ask.set_response_enabled("done", false);
    for entry in [&first, &again] {
        let (asking, one, other) = (ask.downgrade(), first.downgrade(), again.downgrade());
        entry.connect_changed(move |_| {
            if let (Some(ask), Some(one), Some(other)) =
                (asking.upgrade(), one.upgrade(), other.upgrade())
            {
                let same = !one.text().is_empty() && one.text() == other.text();
                ask.set_response_enabled("done", same);
            }
        });
    }
    ask.set_focus(Some(&first));
    let done = ask.choose_future(Some(parent)).await == "done";
    done.then(|| first.text().to_string())
}

/// A file to open, of the types `kinds` names ("ics") under `kind`, or any
/// when it names none. None when canceled.
pub async fn open_file(
    window: &impl IsA<gtk::Window>,
    title: &str,
    kind: &str,
    kinds: &[&str],
) -> Option<PathBuf> {
    let dialog = gtk::FileDialog::builder().title(title).modal(true).build();
    if !kinds.is_empty() {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(kind));
        for pattern in kinds {
            filter.add_suffix(pattern);
        }
        let all = gtk::FileFilter::new();
        all.set_name(Some(t("chat.files")));
        all.add_pattern("*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        filters.append(&all);
        dialog.set_filters(Some(&filters));
    }
    dialog.open_future(Some(window)).await.ok()?.path()
}

/// Where to save a file, `name` offered. None when canceled.
pub async fn save_as(window: &impl IsA<gtk::Window>, title: &str, name: &str) -> Option<PathBuf> {
    let dialog = gtk::FileDialog::builder()
        .title(title)
        .initial_name(name)
        .modal(true)
        .build();
    dialog.save_future(Some(window)).await.ok()?.path()
}

/// The bytes of a picked file, away from the main loop.
pub async fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let path = path.to_path_buf();
    gio::spawn_blocking(move || {
        let size = std::fs::metadata(&path)
            .map_err(|err| err.to_string())?
            .len();
        if size > MAX_READ {
            return Err(t("chat.tooLargeToKeep").to_string());
        }
        std::fs::read(&path).map_err(|err| err.to_string())
    })
    .await
    .unwrap_or_else(|_| Err(t("mcp.failed").into()))
}

/// The text of a picked file.
pub async fn read_text(path: &Path) -> Result<String, String> {
    String::from_utf8(read_bytes(path).await?).map_err(|_| t("errors.notTextFile").to_string())
}

/// Write a picked file whole, so a failure leaves what was there. `private`
/// for one only its owner should read.
pub async fn write_file(path: &Path, data: Vec<u8>, private: bool) -> Result<(), String> {
    let path = path.to_path_buf();
    gio::spawn_blocking(move || write_whole(&path, &data, private).map_err(|err| err.to_string()))
        .await
        .unwrap_or_else(|_| Err(t("mcp.failed").into()))
}

pub fn write_whole(path: &Path, data: &[u8], private: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let beside = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if private { 0o600 } else { 0o666 })
            .open(&beside)?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&beside, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

/// A name offered for a file, made from what a user or a mail called it.
pub fn file_name(name: &str, extension: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_matches('.').trim();
    // The save dialog takes "~" and "~root" for home folders.
    let name = &match name.strip_prefix('~') {
        Some(rest) => format!("_{rest}"),
        None if name.is_empty() => t("common.untitled").to_string(),
        None => name.to_string(),
    };
    // File systems count bytes, up to 255 with what is put around the name.
    let end = (0..=name.len().min(180))
        .rev()
        .find(|at| name.is_char_boundary(*at))
        .unwrap_or_default();
    format!("{}.{extension}", name[..end].trim_end())
}

/// Something a menu offers: its icon, if any, what it says, and what it does.
pub type Choice<'a> = (&'static str, &'a str, Rc<dyn Fn()>);

/// A "More" button whose popover lists what can be done.
pub fn menu(icon: &str, tooltip: &str, items: Vec<Choice>) -> gtk::MenuButton {
    gtk::MenuButton::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .popover(&popover(items))
        .css_classes(["flat", "circular"])
        .build()
}

/// The list of what can be done, to pop up from a button.
pub fn popover(items: Vec<Choice>) -> gtk::Popover {
    let items = items
        .into_iter()
        .map(|(icon, text, run)| Item::new(icon, text, move || run()));
    menus::popover(&vec![items.collect()])
}

impl Window {
    /// What a question goes over: the dialog in front, else the window. A
    /// question just answered is still in front while it fades, and the next
    /// one would go away with it.
    pub fn front(&self) -> gtk::Widget {
        fn over(dialog: Option<adw::Dialog>, window: &impl IsA<gtk::Widget>) -> gtk::Widget {
            match dialog {
                Some(dialog) if !dialog.is::<adw::AlertDialog>() => dialog.upcast(),
                _ => window.clone().upcast(),
            }
        }
        match self.beside.front() {
            Some((window, _)) => over(window.visible_dialog(), &window),
            None => over(self.window.visible_dialog(), &self.window),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_file_is_named_after_what_it_holds() {
        assert_eq!(file_name("Re: a/b", "eml"), "Re a b.eml");
        assert_eq!(file_name(" ../ ", "ics"), "Untitled.ics");
        assert_eq!(file_name("~root", "eml"), "_root.eml");
        assert_eq!(file_name(" ./~ draft", "eml"), "_ draft.eml");
        assert!(file_name(&"é".repeat(300), "eml").len() < 200);
        assert!(file_name(&"🌱".repeat(300), "eml").len() < 200);
        assert!(file_name(&"庭".repeat(300), "eml").len() < 200);
    }

    #[test]
    fn a_file_is_written_whole_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("meron-gnome-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("key.asc");
        write_whole(&path, b"one", true).unwrap();
        write_whole(&path, b"two", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Nothing half-written is left beside it.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert!(write_whole(&dir.join("no/key.asc"), b"x", true).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Picks each of `picks` at once, with saves that hold only for `holds`.
    /// What was saved, and what the row was put back to.
    fn picks(picks: &[u32], holds: fn(usize) -> bool) -> (Vec<usize>, Vec<u32>) {
        let context = glib::MainContext::new();
        let (saved, shown) = (Rc::new(RefCell::new(vec![])), Rc::new(RefCell::new(vec![])));
        context
            .with_thread_default(|| {
                let (saving, showing) = (saved.clone(), shown.clone());
                let pick = picker(
                    0,
                    move |at| {
                        let saving = saving.clone();
                        async move {
                            glib::timeout_future(std::time::Duration::from_millis(5)).await;
                            saving.borrow_mut().push(at);
                            holds(at)
                        }
                    },
                    move |at| showing.borrow_mut().push(at),
                );
                context.block_on(async {
                    for &at in picks {
                        pick(at);
                        glib::timeout_future(std::time::Duration::from_millis(1)).await;
                    }
                    glib::timeout_future(std::time::Duration::from_millis(60)).await;
                });
            })
            .unwrap();
        (saved.take(), shown.take())
    }

    #[test]
    fn the_last_pick_is_saved_last() {
        assert_eq!(picks(&[1, 0], |_| true), (vec![1, 0], vec![]));
        assert_eq!(picks(&[1, 2, 0, 2], |_| true), (vec![1, 2], vec![]));
    }

    #[test]
    fn a_pick_that_does_not_hold_goes_back() {
        assert_eq!(picks(&[1], |_| false), (vec![1], vec![0]));
        assert_eq!(picks(&[1, 2], |at| at == 2), (vec![1, 2], vec![]));
    }
}
