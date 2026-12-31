//! Mail outside the main window's tabs: a conversation in a window of its
//! own, a message's source, and .eml files, saved, opened and printed.

use super::fold::Bodies;
use super::i18n::{because, plain, t, tf};
use super::reader::{Among, MailThread, Place, conversation_column};
use super::thread_search::ThreadSearch;
use super::{APP_NAME, Window, ask, scrolled, str_of};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use webkit::prelude::*;

/// How much of a source is shown: past it is an attachment's encoding.
const SOURCE_SHOWN: usize = 1024 * 1024;

/// A window beside the main one.
struct Other {
    window: glib::WeakRef<adw::Window>,
    /// What it says over. Held weakly, as all it shows is in it.
    toasts: glib::WeakRef<adw::ToastOverlay>,
    /// The conversation it shows, if it is one's.
    thread: String,
}

/// The windows open beside the main one.
#[derive(Default)]
pub struct Beside(RefCell<Vec<Other>>);

impl Beside {
    /// The one the user is in, if it isn't the main window.
    pub fn front(&self) -> Option<(adw::Window, adw::ToastOverlay)> {
        self.0.borrow().iter().find_map(|other| {
            let window = other.window.upgrade().filter(|window| window.is_active())?;
            Some((window, other.toasts.upgrade()?))
        })
    }

    /// The one showing `widget`.
    fn around(&self, widget: &gtk::Widget) -> Option<adw::Window> {
        self.0.borrow().iter().find_map(|other| {
            let window = other.window.upgrade();
            window.filter(|window| widget.is_ancestor(window))
        })
    }

    /// Close those showing a conversation that `gone` says is no more.
    pub fn close_gone(&self, gone: impl Fn(&str) -> bool) {
        let closing: Vec<adw::Window> = {
            let open = self.0.borrow();
            open.iter()
                .filter(|other| !other.thread.is_empty() && gone(&other.thread))
                .filter_map(|other| other.window.upgrade())
                .collect()
        };
        for window in closing {
            // With a dialog open, closing would only close that.
            while let Some(dialog) = window.visible_dialog() {
                dialog.force_close();
                if window.visible_dialog().as_ref() == Some(&dialog) {
                    break;
                }
            }
            window.close();
        }
    }

    /// Whether anything can be done in them.
    pub fn set_sensitive(&self, sensitive: bool) {
        let open: Vec<adw::Window> = {
            let open = self.0.borrow();
            open.iter()
                .filter_map(|other| other.window.upgrade())
                .collect()
        };
        for content in open.iter().filter_map(|window| window.content()) {
            content.set_sensitive(sensitive);
        }
    }

    fn destroy_all(&self) {
        let open: Vec<_> = self.0.take();
        for window in open.iter().filter_map(|other| other.window.upgrade()) {
            window.destroy();
        }
    }
}

/// Where a message's own text is read from: its account, folder and number.
pub fn raw_of(message: &Value) -> Option<Value> {
    let (account, folder) = (str_of(message, "account_id"), str_of(message, "folder_id"));
    let uid: u32 = str_of(message, "id").rsplit('#').next()?.parse().ok()?;
    (!account.is_empty() && !folder.is_empty())
        .then(|| json!({ "account": account, "folder": folder, "uid": uid }))
}

/// A subject as the title of a window.
fn titled(subject: &str) -> &str {
    if subject.trim().is_empty() {
        t("threads.noSubject")
    } else {
        subject
    }
}

/// The page a message is printed as: who wrote it and when, then its own
/// formatting, or its text.
fn print_page(message: &Value) -> String {
    let head = print_head(message);
    let html = str_of(message, "body_html");
    if html.is_empty() {
        return format!(
            "<!doctype html><meta charset=\"utf-8\"><body>{head}{}</body>",
            print_text(message)
        );
    }
    // Inside its own page, so its styles and its policy still hold.
    match html
        .find("<body")
        .and_then(|at| html[at..].find('>').map(|end| at + end + 1))
    {
        Some(at) => format!("{}{head}{}", &html[..at], &html[at..]),
        None => format!("{head}{html}"),
    }
}

/// Several messages as one page to print. Each is in a tree of its own, so
/// one's styles don't reach another. They share one policy, so remote
/// pictures are fetched for all of them or none.
fn print_pages(messages: &[Value], remote: bool) -> String {
    let remote = if remote { " http: https:" } else { "" };
    let mut page = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'none'; style-src 'unsafe-inline'; \
         img-src meron-media: data:{remote}\"><body>"
    );
    for message in messages {
        let html = str_of(message, "body_html");
        let body = if html.is_empty() {
            print_text(message)
        } else {
            // Nothing in it ends its tree early.
            let html = without_template_ends(&html);
            format!("<div><template shadowrootmode=\"open\">{html}</template></div>")
        };
        page.push_str(&format!(
            "<section style=\"margin-bottom:28px\">{}{body}</section>",
            print_head(message)
        ));
    }
    page + "</body>"
}

/// The page with what would end a template, in any case, as text.
fn without_template_ends(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut from = 0;
    for (at, _) in lower.match_indices("</template") {
        out.push_str(&html[from..at]);
        out.push_str("&lt;");
        from = at + 1;
    }
    out + &html[from..]
}

fn print_text(message: &Value) -> String {
    format!(
        "<div style=\"font:11pt sans-serif;white-space:pre-wrap\">{}</div>",
        glib::markup_escape_text(&str_of(message, "body"))
    )
}

/// What stands above a printed message.
fn print_head(message: &Value) -> String {
    let escaped = |text: &str| glib::markup_escape_text(text).to_string();
    let date = super::long_date(message["date"].as_i64().unwrap_or(0));
    let from = match (str_of(message, "from_name"), str_of(message, "from_addr")) {
        (name, address) if name.is_empty() => address,
        (name, address) => format!("{name} <{address}>"),
    };
    let mut head = format!(
        "<h2 style=\"margin:0 0 8px\">{}</h2>",
        escaped(titled(&str_of(message, "subject")))
    );
    for (name, value) in [
        (t("composer.fields.from"), from),
        (t("composer.fields.to"), str_of(message, "to")),
        (t("composer.fields.cc"), str_of(message, "cc")),
        (t("scheduled.date"), date),
    ] {
        if !value.is_empty() {
            head.push_str(&format!("<div><b>{name}:</b> {}</div>", escaped(&value)));
        }
    }
    format!(
        "<div style=\"font:11pt sans-serif;color:#000;border-bottom:1px solid #999;\
         padding-bottom:8px;margin-bottom:12px\">{head}</div>"
    )
}

/// The keys that close a window showing mail.
const CLOSING: &str = "<Control>w|Escape";

impl Window {
    /// A window beside the main one, over which the app says things while it
    /// is in front. `thread` is the conversation it shows, or empty, and
    /// `closing` the keys that close it.
    pub fn beside_window(
        self: &Rc<Self>,
        title: &str,
        size: (i32, i32),
        thread: &str,
        closing: &str,
    ) -> (adw::Window, adw::ToolbarView) {
        let view = adw::ToolbarView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&view));
        let window = adw::Window::builder()
            .title(format!("{title} — {APP_NAME}"))
            .default_width(size.0)
            .default_height(size.1)
            .content(&toasts)
            .build();
        window.set_application(self.window.application().as_ref());
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Managed);
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(closing),
            Some(gtk::NamedAction::new("window.close")),
        ));
        window.add_controller(keys);
        let mut open = self.beside.0.borrow_mut();
        open.retain(|other| other.window.upgrade().is_some());
        open.push(Other {
            window: window.downgrade(),
            toasts: toasts.downgrade(),
            thread: thread.to_string(),
        });
        (window, view)
    }

    /// Take the windows beside the main one away as it goes, asking nothing:
    /// the app goes on for as long as one is open, and closing one with a
    /// dialog open only closes the dialog.
    pub fn end_beside(&self) {
        self.keep_web_places();
        self.beside.destroy_all();
    }

    /// Close the window of its own that `widget` is in. Whether there was one.
    pub fn close_beside_with(&self, widget: &gtk::Widget) -> bool {
        match self.beside.around(widget) {
            Some(window) => {
                window.close();
                true
            }
            None => false,
        }
    }

    /// Bring forward the window of its own that `widget` is in. Whether there
    /// was one.
    pub fn show_beside_with(&self, widget: &gtk::Widget) -> bool {
        let around = self.beside.around(widget);
        match around.filter(|window| window.is_visible()) {
            Some(window) => {
                window.present();
                true
            }
            None => false,
        }
    }

    /// The messages of a conversation.
    pub async fn read_thread(&self, ids: &MailThread) -> Result<Vec<Value>, String> {
        let mut params = ids.params();
        params["thread_id"] = json!(ids.thread_id());
        params["limit"] = json!(50);
        let read = self.core.call("messages.thread", params).await?;
        Ok(read["messages"].as_array().cloned().unwrap_or_default())
    }

    // feature: mail.thread-window
    /// Show a conversation in a window of its own. `place` is where it was
    /// opened from: its messages may each be in another folder.
    pub fn open_in_window(
        self: &Rc<Self>,
        ids: &MailThread,
        subject: &str,
        starred: bool,
        place: Place,
    ) {
        let (w, ids, subject) = (self.clone(), ids.clone(), subject.to_string());
        glib::spawn_future_local(async move {
            let thread_id = ids.thread_id();
            let messages = match w.read_thread(&ids).await {
                Ok(messages) => messages,
                Err(err) => return w.say(&plain(&err)),
            };
            let (window, view) = w.beside_window(titled(&subject), (820, 720), &thread_id, CLOSING);
            let page = w.conversation_page(&ids, &subject, &messages, starred, place);
            view.add_top_bar(&adw::HeaderBar::new());
            view.set_content(Some(&page));
            let (weak, page) = (Rc::downgrade(&w), page.downgrade());
            window.connect_close_request(move |window| {
                // A reply begun here is kept as a draft first.
                match (weak.upgrade(), page.upgrade()) {
                    (Some(w), Some(page)) if !w.may_close_beside(window, page.upcast_ref()) => {
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
            window.present();
        });
    }

    /// Write a message as the server has it to `path`.
    async fn write_raw(&self, message: &Value, path: &Path) -> Result<(), String> {
        let mut params = raw_of(message).ok_or(t("source.failed"))?;
        params["path"] = json!(path);
        self.core.call("messages.saveRaw", params).await.map(|_| ())
    }

    /// A folder of its own for a file on its way, for this user only.
    pub fn passing_folder(&self) -> Result<PathBuf, String> {
        use std::os::unix::fs::DirBuilderExt;
        let root = self.core.profile.opened_files("");
        let dir = root.join(glib::uuid_string_random().as_str());
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|err| err.to_string())?;
        Ok(dir)
    }

    /// The bytes of a message as the server has it.
    async fn raw_bytes(&self, message: &Value) -> Result<Vec<u8>, String> {
        let dir = self.passing_folder()?;
        let path = dir.join("message.eml");
        let read = match self.write_raw(message, &path).await {
            Ok(()) => ask::read_bytes(&path).await,
            Err(err) => Err(err),
        };
        let _ = std::fs::remove_dir_all(&dir);
        read
    }

    // feature: mail.source
    pub fn view_source(self: &Rc<Self>, message: &Value) {
        let (w, message) = (self.clone(), message.clone());
        glib::spawn_future_local(async move {
            let raw = match w.raw_bytes(&message).await {
                Ok(raw) => raw,
                Err(err) => return w.say(&because(t("source.failed"), &err)),
            };
            let subject = str_of(&message, "subject");
            let (window, view) = w.beside_window(titled(&subject), (820, 720), "", CLOSING);
            let cut = raw.len() > SOURCE_SHOWN;
            let text = String::from_utf8_lossy(&raw[..raw.len().min(SOURCE_SHOWN)]);
            // GTK ends text at a zero byte.
            let text = text.replace('\0', "\u{fffd}").replace("\r\n", "\n");
            let buffer = gtk::TextBuffer::builder().text(&*text).build();
            let shown = gtk::TextView::with_buffer(&buffer);
            shown.set_editable(false);
            shown.set_monospace(true);
            shown.set_wrap_mode(gtk::WrapMode::WordChar);
            for margin in ["left-margin", "right-margin", "top-margin", "bottom-margin"] {
                shown.set_property(margin, 12);
            }
            let banner = adw::Banner::builder()
                .title(t("chat.truncated"))
                .revealed(cut)
                .build();
            let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
            copy.set_tooltip_text(Some(t("common.copy")));
            let whole = String::from_utf8_lossy(&raw).replace('\0', "\u{fffd}");
            copy.connect_clicked(move |button| button.clipboard().set_text(&whole));
            let save = gtk::Button::from_icon_name("document-save-symbolic");
            save.set_tooltip_text(Some(t("chat.actions.saveAsEml")));
            let weak = Rc::downgrade(&w);
            save.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.save_message(&message);
                }
            });
            let header = adw::HeaderBar::new();
            header.pack_start(&copy);
            header.pack_start(&save);
            header.set_title_widget(Some(&adw::WindowTitle::new(
                t("chat.actions.showOriginal"),
                &subject,
            )));
            view.add_top_bar(&header);
            view.add_top_bar(&banner);
            view.set_content(Some(&scrolled(&shown)));
            window.present();
        });
    }

    // feature: mail.export-eml
    /// Save one message as a file other mail apps open.
    pub fn save_message(self: &Rc<Self>, message: &Value) {
        let (w, message) = (self.clone(), message.clone());
        glib::spawn_future_local(async move {
            let name = ask::file_name(titled(&str_of(&message, "subject")), "eml");
            let Some(path) =
                ask::save_as(&w.front_window(), t("chat.actions.saveAsEml"), &name).await
            else {
                return;
            };
            let saved = match w.raw_bytes(&message).await {
                Ok(raw) => ask::write_file(&path, raw, true).await,
                Err(err) => Err(err),
            };
            w.say(&match saved {
                Ok(()) => t("chat.messageSaved").to_string(),
                Err(err) => because(t("chat.couldNotSaveMessage"), &err),
            });
        });
    }

    /// Save every message of a conversation, each as a file, in a folder the
    /// user picks.
    pub fn save_messages(self: &Rc<Self>, messages: &[Value]) {
        let messages: Vec<Value> = messages
            .iter()
            .filter(|message| raw_of(message).is_some())
            .cloned()
            .collect();
        if let [only] = messages.as_slice() {
            return self.save_message(only);
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk::FileDialog::builder()
                .title(t("rules.chooseFolder"))
                .modal(true)
                .build();
            let picked = dialog
                .select_folder_future(Some(&w.front_window()))
                .await
                .ok()
                .and_then(|folder| folder.path());
            let Some(folder) = picked else { return };
            let mut saved = 0;
            let mut failed = None;
            for (index, message) in messages.iter().enumerate() {
                let subject = str_of(message, "subject");
                let name = format!("{:02} {}", index + 1, titled(&subject));
                let result = match free_path(&folder, &ask::file_name(&name, "eml")) {
                    Some(path) => match w.raw_bytes(message).await {
                        Ok(raw) => ask::write_file(&path, raw, true).await,
                        Err(err) => Err(err),
                    },
                    None => Err(t("errors.fileNameTaken").to_string()),
                };
                match result {
                    Ok(()) => saved += 1,
                    Err(err) => failed = Some(err),
                }
            }
            w.say(&match failed {
                None => tf("mail.toast.exportedCount", &[("count", &saved)]),
                Some(err) => because(
                    &tf(
                        "mail.toast.exportedWithSkipped",
                        &[("count", &saved), ("failed", &(messages.len() - saved))],
                    ),
                    &err,
                ),
            });
        });
    }

    // feature: mail.print
    /// Print a message, with its own formatting where it has any.
    pub fn print_message(self: &Rc<Self>, message: &Value) {
        let mut message = message.clone();
        if self.shows_remote(&message) {
            message["body_html"] = json!(super::remote::allowed(&str_of(&message, "body_html")));
        }
        self.print(print_page(&message), &str_of(&message, "account_id"));
    }

    /// Print a conversation, its messages one after the other.
    pub fn print_messages(self: &Rc<Self>, messages: &[Value]) {
        match messages {
            [only] => self.print_message(only),
            [first, ..] => {
                // Not where that would load what another one holds back.
                let remote = messages.iter().all(|message| {
                    self.shows_remote(message)
                        || super::remote::loads_nothing(&str_of(message, "body_html"))
                });
                self.print(print_pages(messages, remote), &str_of(first, "account_id"));
            }
            [] => {}
        }
    }

    fn print(self: &Rc<Self>, page: String, account: &str) {
        super::mail_web::serve_media(&self.core);
        let web = webkit::WebView::builder()
            .network_session(&self.mail_session(account))
            .build();
        if let Some(settings) = WebViewExt::settings(&web) {
            settings.set_enable_javascript(false);
        }
        let over = self.front_window();
        let weak = Rc::downgrade(self);
        // Holds the view until the page is with the printer.
        let kept = RefCell::new(Some(web.clone()));
        web.connect_load_changed(move |web, event| {
            if event != webkit::LoadEvent::Finished {
                return;
            }
            let Some(kept) = kept.take() else { return };
            let printing = webkit::PrintOperation::new(web);
            let weak = weak.clone();
            printing.connect_failed(move |_, err| {
                if let Some(w) = weak.upgrade() {
                    w.say(&because(t("chat.couldNotPrintMessage"), &err.message()));
                }
            });
            let held = RefCell::new(Some((kept, printing.clone())));
            let done = Rc::new(move || {
                // After the signal: it is still running in the operation.
                let held = held.take();
                glib::idle_add_local_once(move || drop(held));
            });
            printing.connect_finished({
                let done = done.clone();
                move |_| done()
            });
            // Canceled, nothing is printed, so nothing finishes.
            if printing.run_dialog(Some(&over)) == webkit::PrintOperationResponse::Cancel {
                done();
            }
        });
        web.load_html(&page, Some(super::mail_web::MAIL_BASE));
    }

    /// Have the user pick an .eml file, and show it.
    pub fn pick_eml(self: &Rc<Self>) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let kinds = ["eml"];
            let title = t("eml.open");
            if let Some(path) =
                ask::open_file(&w.window, title, t("settings.sections.messages"), &kinds).await
            {
                w.open_eml(path);
            }
        });
    }

    /// One message in a window of its own, `about` under its subject. Not
    /// shown yet.
    fn message_window(self: &Rc<Self>, message: &Value, about: &str) -> adw::Window {
        let subject = str_of(message, "subject");
        let (window, view) = self.beside_window(titled(&subject), (820, 720), "", CLOSING);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 14);
        let title = super::label(titled(&subject), &["title-3"]);
        title.set_wrap(true);
        column.append(&title);
        let scroll = scrolled(&conversation_column(&column));
        let (bodies, shown) = Bodies::new(&scroll, false);
        let search = ThreadSearch::new(&bodies);
        let row = self.bubble(
            message,
            true,
            &bodies,
            &search,
            Among {
                alone: true,
                ..Default::default()
            },
        );
        column.append(&row);
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(titled(&subject), about)));
        view.add_top_bar(&header);
        view.set_content(Some(&shown));
        window
    }

    /// The same in a tab.
    pub fn open_message_tab(self: &Rc<Self>, message: &Value) {
        let subject = str_of(message, "subject");
        let column = gtk::Box::new(gtk::Orientation::Vertical, 14);
        // Room for the message's actions, over its top edge.
        column.set_margin_top(6);
        let scroll = scrolled(&conversation_column(&column));
        let (bodies, shown) = Bodies::new(&scroll, false);
        let search = ThreadSearch::new(&bodies);
        column.append(&self.bubble(
            message,
            true,
            &bodies,
            &search,
            Among {
                alone: true,
                ..Default::default()
            },
        ));
        shown.set_vexpand(true);
        let view = gtk::Box::new(gtk::Orientation::Vertical, 0);
        view.append(&self.tab_head(titled(&subject)));
        view.append(&shown);
        // It may be asked for in a window beside the main one.
        self.come_forward();
        self.open_tab(&view, titled(&subject), "meron-mail-read-symbolic");
    }

    /// Show one message of a conversation by itself.
    pub fn open_message(self: &Rc<Self>, message: &Value) {
        self.message_window(message, &super::reader::sender_name(message))
            .present();
    }

    // feature: mail.open-eml
    /// Show a message kept as a file, in a window of its own.
    pub fn open_eml(self: &Rc<Self>, path: PathBuf) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            let session = format!("gnome-{}", glib::uuid_string_random());
            // The core puts its attachments here, and takes a copy to read.
            let dir = w.core.profile.eml_files(&session);
            let copied = {
                let (path, dir) = (path.clone(), dir.clone());
                gio::spawn_blocking(move || crate::files::copy_out(&path, &dir, "message.eml"))
                    .await
            };
            let read = match copied {
                Ok(Ok(copy)) => {
                    let params = json!({ "path": copy, "session": session });
                    w.core.call("eml.read", params).await
                }
                Ok(Err(err)) => Err(err.to_string()),
                Err(_) => Err(t("mcp.failed").to_string()),
            };
            let message = match read {
                Ok(message) => message,
                Err(err) => {
                    let _ = std::fs::remove_dir_all(&dir);
                    return w.say(&because(t("mobile.status.openMessageFailed"), &err));
                }
            };
            let file = path.file_name().map(|name| name.to_string_lossy());
            let window = w.message_window(&message, &file.unwrap_or_default());
            // Its attachments last as long as it is open.
            window.connect_destroy(move |_| {
                let _ = std::fs::remove_dir_all(&dir);
            });
            window.present();
        });
    }

    /// The window the user is in, to put a dialog over.
    pub fn front_window(&self) -> gtk::Window {
        match self.beside.front() {
            Some((window, _)) => window.upcast(),
            None => self.window.clone().upcast(),
        }
    }
}

/// `name` in `folder`, with a number where a file there has it already.
pub fn free_path(folder: &Path, name: &str) -> Option<PathBuf> {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    std::iter::once(folder.join(name))
        .chain((2..1000).map(|n| folder.join(format!("{stem} ({n}).{ext}"))))
        .find(|path| !path.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_is_printed_as_one_page() {
        let messages = [
            json!({ "subject": "Plan", "from_addr": "maya@example.org", "body": "a < b" }),
            json!({ "subject": "Re: Plan", "body_html": "<style>p{}</style><p>Hi</p></template>" }),
        ];
        assert!(print_pages(&messages, true).contains("data: http: https:\">"));
        let page = print_pages(&messages, false);
        assert!(!page.contains("https:"));
        assert!(page.contains("a &lt; b"));
        assert!(page.contains("maya@example.org"));
        assert!(page.contains("default-src 'none'"));
        // Each formatted one in a tree of its own, which it can't end.
        assert_eq!(page.matches("<template shadowrootmode").count(), 1);
        assert_eq!(page.matches("</template>").count(), 1);
    }

    #[test]
    fn only_mail_on_a_server_has_a_source() {
        let message = json!({ "id": "a#INBOX#3", "account_id": "a", "folder_id": "INBOX" });
        assert_eq!(raw_of(&message).unwrap()["uid"], 3);
        let sending = json!({ "id": "a#INBOX#local-x", "account_id": "a", "folder_id": "INBOX" });
        assert_eq!(raw_of(&sending), None);
        assert_eq!(raw_of(&json!({ "id": "3" })), None);
    }

    #[test]
    fn a_printed_message_says_whose_it_is() {
        let page = print_page(&json!({
            "subject": "A <b>", "from_addr": "bob@example.org", "body": "1 < 2",
        }));
        assert!(page.contains("A &lt;b&gt;") && page.contains("1 &lt; 2"));
        assert!(!page.contains("Cc:"));
        let page = print_page(&json!({
            "subject": "Hi", "body_html": "<html><head></head><body class=\"x\"><p>One</p></body></html>",
        }));
        let (head, body) = page.split_once("<p>One</p>").unwrap();
        assert!(head.contains("<body class=\"x\">") && head.contains("Hi"));
        assert!(body.starts_with("</body>"));
    }

    #[test]
    fn no_message_ends_its_tree() {
        assert_eq!(
            without_template_ends("é</TEMPLATE><b>x</b></template>"),
            "é&lt;/TEMPLATE><b>x</b>&lt;/template>"
        );
        assert_eq!(without_template_ends("<p>x</p>"), "<p>x</p>");
    }

    #[test]
    fn a_saved_file_replaces_none() {
        let dir = std::env::temp_dir().join(format!("meron-gnome-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "a.eml"), Some(dir.join("a.eml")));
        std::fs::write(dir.join("a.eml"), "").unwrap();
        assert_eq!(free_path(&dir, "a.eml"), Some(dir.join("a (2).eml")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
