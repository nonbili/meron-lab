//! Messages in the reader's language, put there by Meronpan: "Translate" on a
//! message, the bar under it, and the settings. As in Meron, but a message
//! shown with its formatting is translated as plain text.

use super::meronpan::{Agent, PORT, State};
use super::reader::split_at_utf16;
use super::{Window, ask, label, str_of, thread_search};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

const RELEASES: &str = "https://github.com/nonbili/meronpan/releases/latest";
const TARGET: &str = "translation_target";
const AGENT: &str = "translation_backend";
/// The agents outside this computer the user agreed to send text to.
const AGREED: &str = "translation_opted_in_backends";

#[derive(Clone, Debug, PartialEq)]
struct Language {
    tag: String,
    name: String,
}

#[derive(Clone)]
struct Done {
    text: String,
    target: Language,
    by: Agent,
    unchanged: bool,
}

#[derive(Clone, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    /// And how much of the language is here, while that is fetched.
    Working(Option<u32>),
    Failed {
        why: String,
        /// An agent that may do better.
        other: Option<Agent>,
    },
}

/// A message's translation, kept while the app runs.
#[derive(Clone, Default)]
struct Kept {
    original: String,
    target: Option<Language>,
    /// The last one, still shown while another language is on its way.
    done: Option<Done>,
    show_original: bool,
    phase: Phase,
    /// Which asking this belongs to: a later one makes an earlier one moot.
    turn: u64,
}

impl Kept {
    fn shown(&self) -> Option<&Done> {
        self.done
            .as_ref()
            .filter(|done| !done.unchanged && !self.show_original)
    }
}

/// Where a message shows its translation.
struct Place {
    id: String,
    message: Value,
    body: glib::WeakRef<gtk::Box>,
    text: glib::WeakRef<gtk::Label>,
    bar: glib::WeakRef<gtk::Box>,
}

/// Who is to translate, and what else asking takes.
struct Ready {
    agent: Agent,
    agents: Vec<Agent>,
    last_target: String,
}

/// Why it didn't work, and an agent that may do better.
type Failed = (String, Option<Agent>);

/// What a button in the bar does with the message.
type Act = Box<dyn Fn(&Rc<Window>, &Value)>;

#[derive(Default)]
pub struct Translations {
    kept: RefCell<HashMap<String, Kept>>,
    places: RefCell<Vec<Rc<Place>>>,
    languages: RefCell<Vec<Language>>,
    turns: Cell<u64>,
    working: RefCell<HashMap<String, glib::JoinHandle<()>>>,
}

/// What a message says for itself: no quote, and links as they read.
fn own_text(message: &Value) -> String {
    let body = str_of(message, "body");
    let quote = message["body_quote_start"].as_u64();
    let reply = match quote {
        Some(0) => "",
        Some(at) => split_at_utf16(&body, at as usize).map_or(body.as_str(), |(reply, _)| reply),
        None => &body,
    };
    let links = message["body_links"].as_array();
    let read: String = thread_search::pieces(reply, 0, links.map_or(&[], Vec::as_slice))
        .into_iter()
        .map(|piece| piece.text)
        .collect();
    read.trim().to_string()
}

fn same_language_other_name(base: &str) -> Option<&'static str> {
    Some(match base {
        "nb" => "no",
        "no" => "nb",
        "fil" => "tl",
        "tl" => "fil",
        _ => return None,
    })
}

/// A tag's language, and the script it is written in where that is known.
fn parts(tag: &str) -> (String, Option<String>) {
    let tag = tag.trim().replace('_', "-").to_lowercase();
    let mut parts = tag.split('-');
    let base = parts.next().unwrap_or_default().to_string();
    let rest: Vec<&str> = parts.collect();
    let script = rest
        .iter()
        .find(|part| part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()))
        .map(|part| part.to_string())
        .or_else(|| match (base.as_str(), rest.first().copied()) {
            ("zh", Some("tw" | "hk" | "mo" | "cht")) => Some("hant".into()),
            ("zh", Some("cn" | "sg" | "chs")) => Some("hans".into()),
            _ => None,
        });
    (base, script)
}

fn same_language(one: &str, other: &str) -> bool {
    let ((one, script), (other, other_script)) = (parts(one), parts(other));
    let same = one == other || same_language_other_name(&one) == Some(other.as_str());
    let scripts = script.is_none() || other_script.is_none() || script == other_script;
    !one.is_empty() && same && scripts
}

/// The language to translate into at first: the one chosen last, the
/// reader's own, or English.
fn first_target(languages: &[Language], chosen: &str, own: &str) -> Option<Language> {
    let own = own.replace('_', "-");
    let find = |fits: &dyn Fn(&str) -> bool| languages.iter().find(|it| fits(&it.tag));
    find(&|tag| tag == chosen)
        .or_else(|| find(&|tag| tag.eq_ignore_ascii_case(&own)))
        .or_else(|| find(&|tag| parts(tag).0 == parts(&own).0 && same_language(tag, &own)))
        .or_else(|| find(&|tag| same_language(tag, &own)))
        .or_else(|| find(&|tag| tag == "en"))
        .or_else(|| languages.first())
        .cloned()
}

/// The reader's language, such as "de-AT".
fn own_language() -> String {
    glib::language_names()
        .first()
        .map(|name| name.split(['.', '@']).next().unwrap_or_default())
        .filter(|name| !name.is_empty() && *name != "C" && *name != "POSIX")
        .unwrap_or("en")
        .replace('_', "-")
}

/// Languages by their English names, in order. WebKit knows the names.
fn named(tags: &[String]) -> Vec<Language> {
    use webkit::javascriptcore as jsc;
    let context = jsc::Context::new();
    let script = format!(
        "(() => {{ const names = new Intl.DisplayNames(['en'], {{ type: 'language' }});
         return JSON.stringify({}.map(tag => {{
           try {{ return names.of(tag) || tag }} catch {{ return tag }} }})) }})()",
        json!(tags)
    );
    let names = context
        .evaluate(&script)
        .map(|names| names.to_str().to_string());
    let names: Vec<String> = names
        .and_then(|names| serde_json::from_str(&names).ok())
        .unwrap_or_default();
    let mut languages: Vec<Language> = tags
        .iter()
        .enumerate()
        .map(|(at, tag)| Language {
            tag: tag.clone(),
            name: names.get(at).unwrap_or(tag).clone(),
        })
        .collect();
    languages.sort_by_key(|language| language.name.to_lowercase());
    languages
}

/// Who translates: the agent chosen in the settings, or else Meronpan's choice.
fn agent_of(chosen: &str, own: Option<&Agent>, agents: &[Agent]) -> Option<Agent> {
    let usable = |id: &str| {
        let found = agents.iter().find(|agent| agent.id == id);
        found.filter(|agent| agent.available).cloned()
    };
    if !chosen.is_empty() {
        return usable(chosen);
    }
    own.and_then(|own| usable(&own.id).or_else(|| Some(own.clone())))
        .or_else(|| agents.iter().find(|agent| agent.available).cloned())
}

/// What went wrong, in Meron's words.
fn problem(code: &str) -> &'static str {
    match code {
        "agent_not_found" => "No translation agent is available.",
        "agent_auth" => "Sign in to your translation agent and try again.",
        "unknown_language" => "Couldn’t detect this message’s language.",
        "unsupported_language" => "This language pair isn’t available on this device.",
        "offline" => "Connect to the internet to download this language model.",
        "download_failed" => "Couldn’t download the language model. Try again.",
        "too_long" => "This message is too long to translate.",
        "timeout" => "Translation timed out. Try again.",
        "bad_output" => "Received an unexpected response from the translation agent.",
        _ => "Couldn’t translate this message.",
    }
}

fn percent(done: f64, total: f64) -> Option<u32> {
    (total > 0.0).then(|| (done / total * 100.0).round().clamp(1.0, 99.0) as u32)
}

/// Six digits for the user to compare.
fn pairing_code() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:06}", u64::from_le_bytes(bytes) % 1_000_000))
}

/// A question with one way on. Whether it was taken.
async fn offer(parent: &gtk::Widget, title: &str, body: &str, action: &str) -> bool {
    ask::confirm(parent, title, body, action, false).await
}

fn get_meronpan(parent: &gtk::Widget) {
    if let Some(window) = parent.root().and_downcast::<gtk::Window>() {
        super::open_uri(&window, RELEASES);
    }
}

impl Window {
    async fn translation_prefs(&self) -> Value {
        let wanted = json!({ "keys": [TARGET, AGENT, AGREED] });
        let prefs = self.core.call("app.prefsGet", wanted).await;
        prefs.unwrap_or_default()["prefs"].take()
    }

    /// Get Meronpan ready, asking the user for whatever that takes. None when
    /// they left it.
    async fn ready_meronpan(
        self: &Rc<Self>,
        parent: &gtk::Widget,
    ) -> Option<(Option<Agent>, Vec<Agent>)> {
        let mut state = self.meronpan_state(false).await;
        loop {
            state = match state {
                State::Ready { agent, agents } => return Some((agent, agents)),
                State::NotInstalled => {
                    let body = "Install Meronpan, the companion translator app, to translate \
                                messages.";
                    if offer(parent, "Translation Needs Meronpan", body, "_Get Meronpan").await {
                        get_meronpan(parent);
                    }
                    return None;
                }
                State::Incompatible => {
                    let body = "This version of Meronpan isn’t compatible with Meron. Update \
                                Meronpan to continue.";
                    if offer(parent, "Update Meronpan", body, "_Get Meronpan").await {
                        get_meronpan(parent);
                    }
                    return None;
                }
                State::NotRunning(why) => {
                    let mut body = "Start Meronpan in the background to translate messages.".into();
                    if !why.is_empty() {
                        body = format!("{body}\n\n{why}");
                    }
                    let title = "Meronpan Isn’t Running";
                    if !offer(parent, title, &body, "_Open Meronpan").await {
                        return None;
                    }
                    self.meronpan_state(true).await
                }
                State::PortInUse => {
                    let body = format!(
                        "Another app is listening on port {}. Change the port in Meronpan’s \
                         settings, or set a matching one in Preferences.",
                        self.meronpan_port().await
                    );
                    if !offer(parent, "Meronpan’s Port Is in Use", &body, "_Try Again").await {
                        return None;
                    }
                    self.meronpan_state(false).await
                }
                State::NeedsPairing => {
                    if !self.pair_with_meronpan(parent).await {
                        return None;
                    }
                    self.meronpan_state(false).await
                }
            };
        }
    }

    /// Show a code to confirm in Meronpan, until that is done.
    async fn pair_with_meronpan(self: &Rc<Self>, parent: &gtk::Widget) -> bool {
        loop {
            let code = match pairing_code() {
                Ok(code) => code,
                Err(err) => {
                    self.say_in_front(&format!("Couldn't make a code: {err}"));
                    return false;
                }
            };
            let digits = label(&format!("{} {}", &code[..3], &code[3..]), &["title-1"]);
            digits.set_xalign(0.5);
            digits.add_css_class("numeric");
            let waiting = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            waiting.set_halign(gtk::Align::Center);
            waiting.append(&adw::Spinner::new());
            waiting.append(&label("Waiting for Meronpan…", &["dim-label"]));
            let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
            content.append(&digits);
            content.append(&waiting);
            let ask = adw::AlertDialog::new(
                Some("Pair with Meronpan"),
                Some("Confirm this code in Meronpan."),
            );
            ask.set_extra_child(Some(&content));
            ask.add_responses(&[("cancel", "_Cancel")]);
            ask.set_close_response("cancel");
            let paired: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
            let pairing = {
                let (w, paired, ask) = (self.clone(), paired.clone(), ask.downgrade());
                glib::spawn_future_local(async move {
                    let result = w.pair_meronpan(&code).await;
                    paired.replace(Some(result));
                    if let Some(ask) = ask.upgrade() {
                        ask.force_close();
                    }
                })
            };
            ask.choose_future(Some(parent)).await;
            let result = paired.take();
            match result {
                Some(Ok(())) => return true,
                Some(Err(why)) => {
                    if !offer(parent, "Couldn’t Pair with Meronpan", &why, "_Try Again").await {
                        return false;
                    }
                }
                // Canceled. Meronpan sees that nobody waits any more.
                None => {
                    pairing.abort();
                    return false;
                }
            }
        }
    }

    /// "Translate" for a message's menu, if it says anything.
    pub fn translate_choice(self: &Rc<Self>, message: &Value) -> Option<Rc<dyn Fn()>> {
        if own_text(message).is_empty() {
            return None;
        }
        let (w, message) = (Rc::downgrade(self), message.clone());
        Some(Rc::new(move || {
            let Some(w) = w.upgrade() else { return };
            let id = str_of(&message, "id");
            let known = {
                let mut kept = w.translations.kept.borrow_mut();
                match kept.get_mut(&id) {
                    Some(kept) if kept.original != own_text(&message) => false,
                    Some(kept) if matches!(kept.phase, Phase::Working(_)) => true,
                    Some(kept) if kept.phase == Phase::Idle && kept.done.is_some() => {
                        kept.show_original = false;
                        true
                    }
                    _ => false,
                }
            };
            if known {
                w.show_translation(&id);
            } else {
                w.translate(&message, None, None);
            }
        }))
    }

    /// Keep room in a message's card for its translation: `body` gives way
    /// to it.
    pub fn place_translation(self: &Rc<Self>, message: &Value, card: &gtk::Box, body: &gtk::Box) {
        let text = super::reader::body_label("");
        text.set_visible(false);
        let bar = gtk::Box::new(gtk::Orientation::Vertical, 2);
        bar.add_css_class("translation");
        bar.set_visible(false);
        card.insert_child_after(&text, Some(body));
        card.insert_child_after(&bar, Some(&text));
        let id = str_of(message, "id");
        let place = Place {
            id: id.clone(),
            message: message.clone(),
            body: body.downgrade(),
            text: text.downgrade(),
            bar: bar.downgrade(),
        };
        {
            let mut places = self.translations.places.borrow_mut();
            places.retain(|place| place.bar.upgrade().is_some());
            places.push(Rc::new(place));
        }
        self.show_translation(&id);
    }

    /// Show how a message's translation stands, wherever the message is.
    fn show_translation(self: &Rc<Self>, id: &str) {
        let places: Vec<Rc<Place>> = self
            .translations
            .places
            .borrow()
            .iter()
            .filter(|place| place.id == id)
            .cloned()
            .collect();
        let kept = self.translations.kept.borrow().get(id).cloned();
        for place in places {
            let (Some(body), Some(text), Some(bar)) = (
                place.body.upgrade(),
                place.text.upgrade(),
                place.bar.upgrade(),
            ) else {
                continue;
            };
            let kept = kept
                .as_ref()
                .filter(|kept| kept.original == own_text(&place.message));
            let shown = kept.and_then(Kept::shown);
            text.set_label(shown.map_or("", |done| &done.text));
            text.set_visible(shown.is_some());
            body.set_visible(shown.is_none());
            while let Some(child) = bar.first_child() {
                bar.remove(&child);
            }
            bar.set_visible(kept.is_some());
            if let Some(kept) = kept {
                self.fill_bar(&bar, kept, &place.message);
            }
        }
    }

    fn fill_bar(self: &Rc<Self>, bar: &gtk::Box, kept: &Kept, message: &Value) {
        let line = adw::WrapBox::builder()
            .child_spacing(6)
            .line_spacing(2)
            .build();
        let button = |text: &str, run: Act| {
            let button = gtk::Button::builder()
                .label(text)
                .css_classes(["flat", "caption-heading"])
                .build();
            let (w, message) = (Rc::downgrade(self), message.clone());
            button.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    run(&w, &message);
                }
            });
            line.append(&button);
            button
        };
        if let Some(target) = &kept.target {
            let current = target.tag.clone();
            let pick = button(
                &target.name,
                Box::new(move |w, message| w.pick_language(message, &current)),
            );
            pick.set_tooltip_text(Some("Translation Language"));
        }
        let cancel = |w: &Rc<Window>, message: &Value| w.cancel_translation(&str_of(message, "id"));
        let mut note = None;
        match &kept.phase {
            Phase::Working(percent) => {
                line.append(&adw::Spinner::new());
                let text = match percent {
                    Some(percent) => format!("Downloading language… {percent}%"),
                    None => "Translating…".to_string(),
                };
                line.append(&label(&text, &["caption"]));
                button("Cancel", Box::new(cancel));
            }
            Phase::Failed { why, other } => {
                note = Some(why.clone());
                if let Some(other) = other.clone() {
                    let text = format!("Translate with {}", other.name);
                    let target = kept.target.clone();
                    button(
                        &text,
                        Box::new(move |w, message| {
                            w.translate(message, target.clone(), Some(other.clone()));
                        }),
                    );
                }
                let target = kept.target.clone();
                button(
                    "Try Again",
                    Box::new(move |w, message| w.translate(message, target.clone(), None)),
                );
                button("Cancel", Box::new(cancel));
            }
            Phase::Idle => match &kept.done {
                Some(done) if done.unchanged => {
                    note = Some(format!("Already in {}", done.target.name));
                }
                _ => {
                    let text = if kept.show_original {
                        "Show Translation"
                    } else {
                        "Show Original"
                    };
                    button(
                        text,
                        Box::new(|w, message| {
                            let id = str_of(message, "id");
                            if let Some(kept) = w.translations.kept.borrow_mut().get_mut(&id) {
                                kept.show_original = !kept.show_original;
                            }
                            w.show_translation(&id);
                        }),
                    );
                }
            },
        }
        if kept.phase == Phase::Idle
            && let Some(done) = &kept.done
        {
            let by = if done.by.on_device {
                "Email text stays on this device".to_string()
            } else {
                format!("Translated by {}", done.by.name)
            };
            line.append(&label(&by, &["caption", "dim-label"]));
        }
        bar.append(&line);
        if let Some(note) = note {
            let note = label(&note, &["caption", "dim-label"]);
            note.set_wrap(true);
            note.set_ellipsize(gtk::pango::EllipsizeMode::None);
            note.set_xalign(0.0);
            bar.append(&note);
        }
    }

    /// Give up: back to the translation there was before, if any.
    fn cancel_translation(self: &Rc<Self>, id: &str) {
        if let Some(working) = self.translations.working.borrow_mut().remove(id) {
            working.abort();
        }
        {
            let mut all = self.translations.kept.borrow_mut();
            if let Some(kept) = all.get_mut(id) {
                kept.turn = 0;
                kept.phase = Phase::Idle;
                match &kept.done {
                    Some(done) => kept.target = Some(done.target.clone()),
                    None => {
                        all.remove(id);
                    }
                }
            }
        }
        self.show_translation(id);
    }

    fn pick_language(self: &Rc<Self>, message: &Value, current: &str) {
        let parent = self.translation_parent(&str_of(message, "id"));
        let languages = self.translations.languages.borrow().clone();
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Search Languages")
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .css_classes(["navigation-sidebar"])
            .build();
        for language in &languages {
            let row = gtk::ListBoxRow::new();
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let name = label(&language.name, &[]);
            name.set_hexpand(true);
            line.append(&name);
            if language.tag == current {
                line.append(&gtk::Image::from_icon_name("object-select-symbolic"));
            }
            row.set_child(Some(&line));
            list.append(&row);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let page = adw::ToolbarView::new();
        page.add_top_bar(&adw::HeaderBar::new());
        page.add_top_bar(&search);
        page.set_content(Some(&scroll));
        let dialog = adw::Dialog::builder()
            .title("Translation Language")
            .content_width(360)
            .content_height(480)
            .child(&page)
            .focus_widget(&search)
            .build();
        let languages = Rc::new(languages);
        let fits = {
            let (languages, search) = (languages.clone(), search.downgrade());
            move |row: &gtk::ListBoxRow| {
                let typed = search.upgrade().map(|search| search.text().to_lowercase());
                let typed = typed.unwrap_or_default();
                let language = &languages[row.index() as usize];
                language.name.to_lowercase().contains(typed.trim())
                    || language.tag.to_lowercase() == typed.trim()
            }
        };
        let fits = Rc::new(fits);
        let filter = fits.clone();
        list.set_filter_func(move |row| filter(row));
        let filtered = list.downgrade();
        search.connect_search_changed(move |_| {
            if let Some(list) = filtered.upgrade() {
                list.invalidate_filter();
            }
        });
        // Enter takes the first that fits.
        let first = list.downgrade();
        search.connect_activate(move |_| {
            let Some(list) = first.upgrade() else { return };
            let mut at = 0;
            while let Some(row) = list.row_at_index(at) {
                if fits(&row) {
                    row.emit_activate();
                    return;
                }
                at += 1;
            }
        });
        let closing = dialog.downgrade();
        let (w, message, current) = (Rc::downgrade(self), message.clone(), current.to_string());
        list.connect_row_activated(move |_, row| {
            if let Some(dialog) = closing.upgrade() {
                dialog.close();
            }
            let Some(w) = w.upgrade() else { return };
            let picked = languages[row.index() as usize].clone();
            let id = str_of(&message, "id");
            let failed = w
                .translations
                .kept
                .borrow()
                .get(&id)
                .is_some_and(|kept| matches!(kept.phase, Phase::Failed { .. }));
            if picked.tag == current && !failed {
                return;
            }
            let (keeping, tag) = (w.clone(), picked.tag.clone());
            glib::spawn_future_local(async move { keeping.set_pref(TARGET, json!(tag)).await });
            w.translate(&message, Some(picked), None);
        });
        dialog.present(Some(&parent));
    }

    /// The window a message's questions belong over.
    fn translation_parent(&self, id: &str) -> gtk::Widget {
        let places = self.translations.places.borrow();
        let shown = places
            .iter()
            .rev()
            .filter(|place| place.id == id)
            .filter_map(|place| place.bar.upgrade())
            .find_map(|bar| bar.root());
        shown.map_or_else(|| self.window.clone().upcast(), |root| root.upcast())
    }

    /// Translate a message into `target`, or the language chosen last.
    fn translate(self: &Rc<Self>, message: &Value, target: Option<Language>, by: Option<Agent>) {
        let id = str_of(message, "id");
        let original = own_text(message);
        if original.is_empty() {
            return;
        }
        if let Some(before) = self.translations.working.borrow_mut().remove(&id) {
            before.abort();
        }
        let turn = self.translations.turns.get() + 1;
        self.translations.turns.set(turn);
        {
            let mut all = self.translations.kept.borrow_mut();
            let kept = all.entry(id.clone()).or_default();
            if kept.original != original {
                *kept = Kept {
                    original,
                    ..Kept::default()
                };
            }
            kept.target = target.clone().or(kept.target.take());
            kept.phase = Phase::Working(None);
            kept.turn = turn;
        }
        self.show_translation(&id);
        let w = self.clone();
        glib::spawn_future_local(async move {
            // Never aborted: a dialog can't lose who waits for its answer.
            let ready = w.prepare_translation(&id, by).await;
            if !w.is_wanted(&id, turn) {
                return;
            }
            match ready {
                Ok(Some(ready)) => {
                    let (again, asked) = (w.clone(), id.clone());
                    let working = glib::spawn_future_local(async move {
                        let result = again.run_translation(&asked, turn, target, ready).await;
                        again.translations.working.borrow_mut().remove(&asked);
                        if let Err(failed) = result {
                            again.fail_translation(&asked, turn, failed);
                        }
                    });
                    w.translations.working.borrow_mut().insert(id, working);
                }
                // Left at a question.
                Ok(None) => w.cancel_translation(&id),
                Err(failed) => w.fail_translation(&id, turn, failed),
            }
        });
    }

    fn is_wanted(&self, id: &str, turn: u64) -> bool {
        let kept = self.translations.kept.borrow();
        kept.get(id).is_some_and(|kept| kept.turn == turn)
    }

    fn fail_translation(self: &Rc<Self>, id: &str, turn: u64, (why, other): Failed) {
        self.change_translation(id, turn, |kept| {
            kept.phase = Phase::Failed { why, other };
        });
    }

    fn change_translation(self: &Rc<Self>, id: &str, turn: u64, change: impl FnOnce(&mut Kept)) {
        {
            let mut all = self.translations.kept.borrow_mut();
            let Some(kept) = all.get_mut(id).filter(|kept| kept.turn == turn) else {
                return;
            };
            change(kept);
        }
        self.show_translation(id);
    }

    /// See that there is someone to translate, and that the user agrees to
    /// them. None when they don't.
    async fn prepare_translation(
        self: &Rc<Self>,
        id: &str,
        by: Option<Agent>,
    ) -> Result<Option<Ready>, Failed> {
        let parent = self.translation_parent(id);
        let Some((own, agents)) = self.ready_meronpan(&parent).await else {
            return Ok(None);
        };
        let prefs = self.translation_prefs().await;
        let chosen = by.or_else(|| agent_of(&str_of(&prefs, AGENT), own.as_ref(), &agents));
        let Some(agent) = chosen else {
            return Err((problem("agent_not_found").into(), None));
        };
        if !agent.on_device {
            let mut agreed = prefs[AGREED].as_array().cloned().unwrap_or_default();
            if !agreed.iter().any(|id| *id == agent.id) {
                let title = format!("Translate with {}?", agent.name);
                let body = format!("Email text will be sent to {} for translation.", agent.name);
                if !offer(&parent, &title, &body, "_Translate").await {
                    return Ok(None);
                }
                agreed.push(json!(agent.id));
                self.set_pref(AGREED, json!(agreed)).await;
            }
        }
        Ok(Some(Ready {
            agent,
            agents,
            last_target: str_of(&prefs, TARGET),
        }))
    }

    // feature: mail.translate
    // Meron's translate.status, translate.languages and translate.text.
    async fn run_translation(
        self: &Rc<Self>,
        id: &str,
        turn: u64,
        target: Option<Language>,
        Ready {
            agent,
            agents,
            last_target,
        }: Ready,
    ) -> Result<(), Failed> {
        let plain = |why: String| (why, None);
        if self.translations.languages.borrow().is_empty() {
            let known = self
                .ask_meronpan("meron.translate.languages", json!({}), None)
                .await
                .map_err(plain)?;
            let tags: Vec<String> = known["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tag| tag.as_str().map(str::to_string))
                .collect();
            self.translations.languages.replace(named(&tags));
        }
        let target = target.or_else(|| {
            let languages = self.translations.languages.borrow();
            first_target(&languages, &last_target, &own_language())
        });
        let Some(target) = target else {
            return Err(plain(problem("unsupported_language").into()));
        };
        let mut text = String::new();
        self.change_translation(id, turn, |kept| {
            kept.target = Some(target.clone());
            text = kept.original.clone();
        });
        let progress = |done: f64, total: f64| {
            self.change_translation(id, turn, |kept| {
                kept.phase = Phase::Working(percent(done, total));
            });
        };
        let asked = json!({
            "text": text,
            "targetLanguage": target.tag,
            // Always named: what was agreed to is what gets the text.
            "backend": agent.id,
        });
        let answer = self
            .ask_meronpan("meron.translate.text", asked, Some(&progress))
            .await
            .map_err(plain)?;
        let code = str_of(&answer, "problem");
        if !code.is_empty() {
            let other = agents
                .iter()
                .find(|other| other.available && !other.on_device && other.id != agent.id)
                .filter(|_| code == "unsupported_language")
                .cloned();
            return Err((problem(&code).into(), other));
        }
        let translated = str_of(&answer, "text");
        let unchanged = translated.trim() == text.trim()
            || same_language(&str_of(&answer, "sourceLanguage"), &target.tag);
        self.change_translation(id, turn, |kept| {
            kept.done = Some(Done {
                text: translated,
                target,
                by: agent,
                unchanged,
            });
            kept.show_original = false;
            kept.phase = Phase::Idle;
        });
        Ok(())
    }

    /// Meronpan in the settings: how it stands, who translates, its port.
    pub fn translation_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title("Translation")
            .build();
        self.fill_translation_group(&group, Rc::default());
        group
    }

    fn fill_translation_group(
        self: &Rc<Self>,
        group: &adw::PreferencesGroup,
        rows: Rc<RefCell<Vec<gtk::Widget>>>,
    ) {
        let (w, group) = (self.clone(), group.downgrade());
        glib::spawn_future_local(async move {
            let state = w.meronpan_state(false).await;
            let prefs = w.translation_prefs().await;
            let own = w.core.call("app.prefsGet", json!({ "keys": [PORT] })).await;
            let own = own.unwrap_or_default()["prefs"][PORT].as_u64().unwrap_or(0);
            let port = w.meronpan_port().await;
            let Some(group) = group.upgrade() else { return };
            for row in rows.take() {
                group.remove(&row);
            }
            let again: Rc<dyn Fn()> = {
                let (w, group, rows) = (Rc::downgrade(&w), group.downgrade(), rows.clone());
                Rc::new(move || {
                    if let (Some(w), Some(group)) = (w.upgrade(), group.upgrade()) {
                        w.fill_translation_group(&group, rows.clone());
                    }
                })
            };
            let add = |row: gtk::Widget| {
                group.add(&row);
                rows.borrow_mut().push(row);
            };
            add(w.meronpan_row(&state, &again).upcast());
            if let State::Ready { agents, .. } = &state {
                add(w.agent_row(agents, &str_of(&prefs, AGENT)).upcast());
            }
            add(w.port_row(own, port, again).upcast());
        });
    }

    fn meronpan_row(self: &Rc<Self>, state: &State, again: &Rc<dyn Fn()>) -> adw::ActionRow {
        let (stands, action) = match state {
            State::Ready { .. } => ("Connected", "Forget Pairing"),
            State::NeedsPairing => ("Pairing required", "Pair"),
            State::NotRunning(_) => ("Not running", "Open Meronpan"),
            State::NotInstalled => ("Not installed", "Get Meronpan"),
            State::Incompatible => ("Update required", "Get Meronpan"),
            State::PortInUse => ("Port in use", "Try Again"),
        };
        let row = adw::ActionRow::builder()
            .title("Meronpan")
            .subtitle(stands)
            .build();
        let button = gtk::Button::builder()
            .label(action)
            .valign(gtk::Align::Center)
            .build();
        row.add_suffix(&button);
        let (w, again, state) = (Rc::downgrade(self), again.clone(), state.clone());
        button.connect_clicked(move |button| {
            let Some(w) = w.upgrade() else { return };
            let (again, state) = (again.clone(), state.clone());
            let parent = button.clone().upcast::<gtk::Widget>();
            glib::spawn_future_local(async move {
                match state {
                    State::Ready { .. } => {
                        w.forget_meronpan().await;
                        w.translations.languages.take();
                    }
                    State::NeedsPairing => {
                        w.pair_with_meronpan(&parent).await;
                    }
                    State::NotRunning(_) => {
                        parent.set_sensitive(false);
                        if let State::NotRunning(why) = w.meronpan_state(true).await {
                            w.say_in_front(&format!("Couldn't open Meronpan: {why}"));
                        }
                    }
                    State::NotInstalled | State::Incompatible => get_meronpan(&parent),
                    State::PortInUse => {}
                }
                again();
            });
        });
        row
    }

    fn agent_row(self: &Rc<Self>, agents: &[Agent], chosen: &str) -> adw::ComboRow {
        let usable: Vec<Agent> = agents.iter().filter(|it| it.available).cloned().collect();
        let mut names = vec!["Meronpan Default".to_string()];
        names.extend(usable.iter().map(|agent| agent.name.clone()));
        let mut ids = vec![String::new()];
        ids.extend(usable.into_iter().map(|agent| agent.id));
        let at = ids.iter().position(|id| id == chosen).unwrap_or(0);
        let w = Rc::downgrade(self);
        ask::combo(
            "Translation Agent",
            "Which installed agent translates messages",
            &names,
            at,
            move |at| {
                let (w, id) = (w.upgrade(), ids[at].clone());
                async move {
                    match w {
                        Some(w) => w.set_pref(AGENT, json!(id)).await,
                        None => false,
                    }
                }
            },
        )
    }

    /// `own` is the port set here, 0 for none; `port` the one in use.
    fn port_row(self: &Rc<Self>, own: u64, port: u16, again: Rc<dyn Fn()>) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
            .title(if own == 0 {
                format!("Meronpan Port (automatic: {port})")
            } else {
                "Meronpan Port (empty for automatic)".to_string()
            })
            .input_purpose(gtk::InputPurpose::Digits)
            .show_apply_button(true)
            .build();
        if own != 0 {
            row.set_text(&own.to_string());
        }
        let w = Rc::downgrade(self);
        row.connect_apply(move |row| {
            let Some(w) = w.upgrade() else { return };
            let Some(port) = port_typed(&row.text()) else {
                w.say_in_front("Enter a port between 1024 and 65535");
                return;
            };
            let again = again.clone();
            glib::spawn_future_local(async move {
                w.set_pref(PORT, json!(port)).await;
                w.translations.languages.take();
                again();
            });
        });
        row
    }
}

/// The port typed: 0 for none of one's own.
fn port_typed(typed: &str) -> Option<u16> {
    match typed.trim() {
        "" => Some(0),
        typed => typed.parse().ok().filter(|port| *port >= 1024),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn languages(tags: &[&str]) -> Vec<Language> {
        let of = |tag: &&str| Language {
            tag: tag.to_string(),
            name: tag.to_string(),
        };
        tags.iter().map(of).collect()
    }

    #[test]
    fn only_what_the_sender_wrote_is_translated() {
        let message = json!({ "body": "Hallo [hier](https://x.test/)\n\n> alt",
            "body_quote_start": 31,
            "body_links": [{ "start": 6, "end": 29, "label": "hier", "href": "https://x.test/" }] });
        assert_eq!(own_text(&message), "Hallo hier");
        assert_eq!(
            own_text(&json!({ "body": "> alt", "body_quote_start": 0 })),
            ""
        );
        assert_eq!(own_text(&json!({ "body": " Hallo\n" })), "Hallo");
    }

    #[test]
    fn languages_are_the_same_by_any_name() {
        assert!(same_language("de", "de-AT"));
        assert!(same_language("nb", "no"));
        assert!(same_language("zh-TW", "zh-Hant"));
        assert!(!same_language("zh-CN", "zh-Hant"));
        assert!(!same_language("", ""));
        assert!(!same_language("de", "en"));
    }

    #[test]
    fn the_first_language_is_the_readers() {
        let known = languages(&["de", "en", "nb", "zh-Hans", "zh-Hant"]);
        let first = |chosen: &str, own: &str| first_target(&known, chosen, own).unwrap().tag;
        assert_eq!(first("de", "ja"), "de");
        assert_eq!(first("", "de_AT"), "de");
        assert_eq!(first("", "zh-TW"), "zh-Hant");
        assert_eq!(first("", "no"), "nb");
        assert_eq!(first("gone", "ja"), "en");
        assert_eq!(first_target(&[], "", "en"), None);
    }

    #[test]
    fn an_agent_that_is_gone_is_not_replaced_unasked() {
        let agent = |id: &str, available| Agent {
            id: id.into(),
            available,
            ..Agent::default()
        };
        let all = [agent("a", false), agent("b", true)];
        assert_eq!(agent_of("a", Some(&all[1]), &all), None);
        assert_eq!(agent_of("b", None, &all).unwrap().id, "b");
        assert_eq!(agent_of("", None, &all).unwrap().id, "b");
        assert_eq!(agent_of("", None, &[]), None);
    }

    #[test]
    fn a_port_is_typed_or_left_out() {
        assert_eq!(port_typed(" "), Some(0));
        assert_eq!(port_typed("43900"), Some(43900));
        assert_eq!(port_typed("80"), None);
        assert_eq!(port_typed("70000"), None);
        assert_eq!(port_typed("x"), None);
    }

    #[test]
    fn a_code_has_six_digits() {
        let code = pairing_code().unwrap();
        assert!(code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()));
    }
}
