//! What the core reports as it works, kept in a file to look at or hand on
//! when something goes wrong, with addresses and the home folder masked, as
//! in Meron.

use super::{Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// How many of the last lines are shown and saved.
const LINES: usize = 1000;
/// Past this size the file starts over, with the one before it kept.
const LARGE: u64 = 2 * 1024 * 1024;

const ABOUT: &str = "Addresses below are masked to their first letter and domain (j***@example.org),\n\
                     and your home folder is shown as ~. Look it over before sharing it.\n\n";

fn open(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > LARGE) {
        std::fs::rename(path, path.with_extension("log.old"))?;
    }
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

/// Pass on what `from` says to the terminal, and to the log at `path`.
pub fn keep(from: impl Read + Send + 'static, path: PathBuf) {
    let mut file = open(&path)
        .map_err(|err| eprintln!("meron-gnome: no log: {err}"))
        .ok();
    if let Some(crashes) = file.as_ref().and_then(|file| file.try_clone().ok()) {
        keep_crashes(crashes);
    }
    std::thread::spawn(move || {
        for line in BufReader::new(from).split(b'\n') {
            let Ok(mut line) = line else { break };
            line.push(b'\n');
            let _ = std::io::stderr().write_all(&line);
            if let Some(file) = &mut file {
                let _ = file.write_all(&line);
            }
        }
    });
}

/// A crash of this app is worth most in the log.
fn keep_crashes(file: std::fs::File) {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |crash| {
        let _ = writeln!(&file, "meron-gnome: {crash}");
        usual(crash);
    }));
}

/// `text` with each address cut to its first letter and domain.
fn mask_addresses(text: &str) -> String {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let mut masked = String::with_capacity(text.len());
    for (at, part) in text.split('@').enumerate() {
        if at > 0 {
            let name = masked.len() - masked.chars().rev().take_while(|c| local(*c)).count();
            let domain = part
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            if name < masked.len() && domain {
                masked.truncate(name + 1);
                masked.push_str("***");
            }
            masked.push('@');
        }
        masked.push_str(part);
    }
    masked
}

/// The core names some accounts "alice-example-org": masked like the address
/// it was made from.
fn mask_ids(text: String, accounts: &[(String, String)]) -> String {
    accounts
        .iter()
        .filter(|(id, address)| !id.contains('@') && address.contains('@'))
        .fold(text, |text, (id, address)| text.replace(id, address))
}

fn masked(text: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    let text = if home.len() > 1 {
        text.replace(home, "~")
    } else {
        text.to_string()
    };
    mask_addresses(&text)
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.trim_end().lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// The end of the log, fit to be shown.
async fn read(path: PathBuf, accounts: Vec<(String, String)>) -> Result<String, String> {
    gtk::gio::spawn_blocking(move || match std::fs::read(&path) {
        Ok(bytes) => {
            let home = glib::home_dir().to_string_lossy().to_string();
            let text = tail(&String::from_utf8_lossy(&bytes), LINES);
            Ok(masked(&mask_ids(text, &accounts), &home))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(err.to_string()),
    })
    .await
    .unwrap_or_else(|_| Err("something went wrong".into()))
}

impl Window {
    // feature: app.logs
    pub fn show_log(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let accounts = w
                .accounts
                .borrow()
                .iter()
                .map(|account| (str_of(account, "id"), str_of(account, "email")))
                .collect();
            let log = match read(w.core.profile.log(), accounts).await {
                Ok(log) => log,
                Err(err) => return w.say_in_front(&format!("Couldn't read the log: {err}")),
            };
            let save = gtk::Button::builder()
                .label("Save As…")
                .sensitive(!log.is_empty())
                .build();
            let header = adw::HeaderBar::new();
            header.pack_start(&save);
            let content: gtk::Widget = if log.is_empty() {
                adw::StatusPage::builder()
                    .icon_name("text-x-generic-symbolic")
                    .title("Nothing Logged Yet")
                    .build()
                    .upcast()
            } else {
                let text = gtk::Label::builder()
                    .label(&log)
                    .selectable(true)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .xalign(0.0)
                    .yalign(0.0)
                    .css_classes(["monospace", "caption"])
                    .margin_top(12)
                    .margin_bottom(12)
                    .margin_start(12)
                    .margin_end(12)
                    .build();
                let scroll = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .child(&text)
                    .build();
                // The newest lines are at the end: start there, once the
                // text has its height.
                let at = scroll.vadjustment();
                let started = std::cell::Cell::new(false);
                at.connect_upper_notify(move |at| {
                    if at.upper() > at.page_size() && !started.replace(true) {
                        let at = at.clone();
                        glib::idle_add_local_once(move || at.set_value(at.upper()));
                    }
                });
                scroll.upcast()
            };
            let view = adw::ToolbarView::new();
            view.add_top_bar(&header);
            let toasts = adw::ToastOverlay::new();
            toasts.set_child(Some(&content));
            view.set_content(Some(&toasts));
            let dialog = adw::Dialog::builder()
                .title("Log")
                .content_width(820)
                .content_height(620)
                .child(&view)
                .build();
            let weak = Rc::downgrade(&w);
            save.connect_clicked(move |_| {
                let (Some(w), text) = (weak.upgrade(), format!("{ABOUT}{log}\n")) else {
                    return;
                };
                let toasts = toasts.clone();
                glib::spawn_future_local(async move {
                    let Some(path) = ask::save_as(&w.window, "Save Log", "meron-log.txt").await
                    else {
                        return;
                    };
                    let said = match ask::write_file(&path, text.into_bytes(), false).await {
                        Ok(()) => "Log saved".to_string(),
                        Err(err) => format!("Couldn't save the log: {err}"),
                    };
                    toasts.add_toast(adw::Toast::new(&said));
                });
            });
            dialog.present(Some(&w.front()));
            save.grab_focus();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_masked() {
        assert_eq!(
            mask_addresses("sync alice@example.org/INBOX, <b.c+d@x.org>"),
            "sync a***@example.org/INBOX, <b***@x.org>"
        );
        assert_eq!(mask_addresses("a@b@c.org @ x@ y"), "a***@b***@c.org @ x@ y");
        assert_eq!(mask_addresses("é@x.org"), "é@x.org");
        assert_eq!(mask_addresses("none"), "none");
    }

    #[test]
    fn the_home_folder_is_not_named() {
        assert_eq!(
            masked("open /home/alice/.config/meron", "/home/alice/"),
            "open ~/.config/meron"
        );
        assert_eq!(masked("/a", "/"), "/a");
    }

    #[test]
    fn accounts_are_masked_by_their_address() {
        let accounts = [("alice-example-org".into(), "alice@example.org".into())];
        let text = mask_ids("idle: alice-example-org/INBOX".into(), &accounts);
        assert_eq!(mask_addresses(&text), "idle: a***@example.org/INBOX");
    }

    #[test]
    fn only_the_end_is_shown() {
        assert_eq!(tail("1\n2\n3\n", 2), "2\n3");
        assert_eq!(tail("1\n", 5), "1");
        assert_eq!(tail("", 5), "");
    }
}
