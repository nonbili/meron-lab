//! Mail rules, as pages of Preferences: what they do with mail that matches,
//! in which order, and what they did lately. The core keeps and runs them.

use super::i18n::{Msg, because, fill_in, msg, plain, t, tf};
use super::settings::{SettingsDialog, WeakSettingsDialog};
use super::{Window, ask, compose, folders, long_date, str_of};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const ACTIVITY_SHOWN: usize = 20;
/// How often a run under way is looked at.
const RUN_POLL: Duration = Duration::from_millis(1500);
/// Ten years, the longest the core waits.
const LONGEST_DELAY: f64 = 315_360_000.0;

/// What a condition looks at: its field, and how it reads.
const FIELDS: &[(&str, Msg)] = &[
    ("from", msg("composer.fields.from")),
    ("to", msg("composer.fields.to")),
    ("participant", msg("rules.field.participant")),
    ("subject", msg("composer.fields.subject")),
    ("body", msg("rules.field.body")),
    ("subject_or_body", msg("rules.field.subjectOrBody")),
    ("attachment_name", msg("rules.field.attachmentName")),
    ("folder", msg("rules.field.folder")),
    ("tag", msg("rules.field.tag")),
    ("attachment", msg("filters.hasAttachment")),
    ("unread", msg("filters.unread")),
    ("starred", msg("filters.starred")),
];

const TIMINGS: &[(&str, Msg)] = &[
    ("now", msg("rules.timing.now")),
    ("arrival", msg("rules.timing.arrival")),
    ("read", msg("rules.timing.read")),
    ("age", msg("rules.timing.age")),
];
const UNITS: &[(Msg, i64)] = &[
    (msg("rules.unit.minutes"), 60),
    (msg("rules.unit.hours"), 3600),
    (msg("rules.unit.days"), 86400),
];

/// Whether a field is compared with something, rather than true or not.
fn is_valued(field: &str) -> bool {
    !matches!(field, "attachment" | "unread" | "starred")
}

/// Whether a field reads text, which can be a pattern.
fn is_text(field: &str) -> bool {
    matches!(
        field,
        "from" | "to" | "participant" | "subject" | "body" | "subject_or_body" | "attachment_name"
    )
}

/// Whether a field is compared with addresses.
fn is_address(field: &str) -> bool {
    matches!(field, "from" | "to" | "participant")
}

/// Whether a field takes several values, separated by commas, any of which
/// will do.
fn is_list(field: &str) -> bool {
    is_address(field) || matches!(field, "subject" | "attachment_name")
}

/// Whether a field needs the message downloaded, which sent mail isn't yet.
fn reads_body(field: &str) -> bool {
    matches!(field, "body" | "subject_or_body")
}

fn field_name(field: &str) -> &str {
    FIELDS
        .iter()
        .find(|(known, _)| *known == field)
        // Search text, which only a rule from before rows has.
        .map_or(t("kanban.actions.search"), |(_, name)| name.t())
}

/// Whether a condition says something: a row left blank is none.
fn is_set(condition: &Value) -> bool {
    let field = str_of(condition, "field");
    !is_valued(&field)
        || !str_of(condition, "value").trim().is_empty()
        || condition["regex"] == true
        || matches!(field.as_str(), "folder" | "attachment_name")
}

/// The addresses typed for a condition, each `Name <address>` as its address
/// alone. The parts of a name written `Lee, Ann <ann@x>` go: any one of the
/// values will do, so `Lee` would take everyone with it in their name.
fn bare_addresses(typed: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut changed = false;
    for entry in compose::split_addresses(typed) {
        let address = compose::address_as_written(&entry);
        if address != entry && entry.ends_with('>') && compose::is_bare_address(address) {
            changed = true;
            while kept.last().is_some_and(|before| !before.contains('@')) {
                kept.pop();
            }
            kept.push(address.to_string());
        } else {
            kept.push(entry);
        }
    }
    if changed {
        kept.join(", ")
    } else {
        typed.to_string()
    }
}

/// A condition on addresses with those alone. A pattern stays as written.
fn with_bare_addresses(mut condition: Value) -> Value {
    if is_address(&str_of(&condition, "field")) && condition["regex"] != true {
        condition["value"] = json!(bare_addresses(&str_of(&condition, "value")));
    }
    condition
}

/// What is to be known of `conditions` as they are written.
fn hints(conditions: &[Value]) -> String {
    let any = |fits: &dyn Fn(&str, bool) -> bool| {
        conditions
            .iter()
            .any(|condition| fits(&str_of(condition, "field"), condition["regex"] == true))
    };
    let mut hints = vec![t("rules.queryHint")];
    if any(&|field, regex| is_list(field) && !regex) {
        hints.push(t("rules.valuesHint"));
    }
    if any(&|field, _| field == "to") {
        hints.push(t("rules.toHint"));
    }
    if any(&|field, _| field == "participant") {
        hints.push(t("rules.participantHint"));
    }
    if any(&|_, regex| regex) {
        hints.push(t("rules.patternHint"));
    }
    hints.join("\n")
}

fn condition_text(condition: &Value) -> String {
    let field = str_of(condition, "field");
    let value = str_of(condition, "value");
    let mut text = field_name(&field).to_string();
    if is_valued(&field) {
        text.push_str(": ");
        if condition["regex"] == true {
            text.push_str(&format!("/{value}/"));
        } else {
            text.push_str(value.trim());
        }
    }
    let options: Vec<&str> = [
        ("ignore_accents", t("rules.ignoreAccents")),
        ("skip_quoted", t("rules.skipQuoted")),
    ]
    .iter()
    .filter(|(key, _)| condition[*key] == true)
    .map(|(_, name)| *name)
    .collect();
    if !options.is_empty() {
        text.push_str(&format!(" ({})", options.join(", ")));
    }
    if condition["negate"] == true {
        text = tf("rules.summary.not", &[("condition", &text)]);
    }
    text
}

/// What mail a rule takes, on a line.
fn conditions_text(rule: &Value) -> String {
    let parts: Vec<String> = list(&rule["conditions"])
        .iter()
        .filter(|condition| is_set(condition))
        .map(condition_text)
        .collect();
    match parts.len() {
        0 => t("rules.allMail").into(),
        1 => parts[0].clone(),
        _ if rule["match_any"] == true => {
            tf("rules.summaryAny", &[("conditions", &parts.join(" · "))])
        }
        _ => parts.join(" · "),
    }
}

/// What a rule goes by: its name, or else its conditions.
fn rule_title(rule: &Value) -> String {
    match str_of(rule, "name") {
        name if name.trim().is_empty() => conditions_text(rule),
        name => name,
    }
}

/// A delay as the largest unit that says it whole.
fn split_delay(seconds: i64) -> (i64, usize) {
    let unit = (0..UNITS.len())
        .rev()
        .find(|at| seconds > 0 && seconds % UNITS[*at].1 == 0)
        .unwrap_or(0);
    (seconds / UNITS[unit].1, unit)
}

/// An amount typed, in seconds. None when it isn't usable.
fn delay_of(amount: &str, unit: usize) -> Option<i64> {
    let amount: f64 = amount.trim().replace(',', ".").parse().ok()?;
    let seconds = (amount * UNITS.get(unit)?.1 as f64).round();
    (0.0..=LONGEST_DELAY)
        .contains(&seconds)
        .then_some(seconds as i64)
}

fn timing_of(rule: &Value) -> &str {
    let delay = rule["delay_seconds"].as_i64().unwrap_or(0);
    match rule["trigger"].as_str().unwrap_or("arrival") {
        "arrival" | "" if delay == 0 => "now",
        "" => "arrival",
        trigger => trigger,
    }
}

fn timing_text(rule: &Value) -> Option<String> {
    let (amount, unit) = split_delay(rule["delay_seconds"].as_i64().unwrap_or(0));
    let duration = tf(
        [
            "rules.duration.minutes",
            "rules.duration.hours",
            "rules.duration.days",
        ][unit],
        &[("count", &amount)],
    );
    match timing_of(rule) {
        "arrival" => Some(tf("rules.summary.arrival", &[("duration", &duration)])),
        "read" => Some(tf("rules.summary.read", &[("duration", &duration)])),
        "age" => Some(tf("rules.summary.age", &[("duration", &duration)])),
        _ => None,
    }
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn texts(value: &Value) -> Vec<String> {
    list(value)
        .iter()
        .filter_map(|text| text.as_str().map(str::to_string))
        .collect()
}

fn blank_condition() -> Value {
    json!({ "field": "from", "value": "", "negate": false, "regex": false })
}

fn new_rule() -> Value {
    json!({
        "id": "", "conditions": [blank_condition()], "match_any": false,
        "trigger": "arrival", "delay_seconds": 0, "tags": [], "mark_read": false,
        "star": false, "move_to": "", "folder": "", "folder_account": "",
        "accounts": [], "copy_folder": "", "copy_account": "", "forward_to": "",
        "disabled": false, "sent": false,
    })
}

/// What a rule for sent mail can't do, taken out of it: such a rule acts at
/// once, before any body is here, and only moves mail out of its account.
fn for_sent(rule: &mut Value) {
    rule["sent"] = json!(true);
    rule["trigger"] = json!("arrival");
    rule["delay_seconds"] = json!(0);
    rule["mark_read"] = json!(false);
    rule["forward_to"] = json!("");
    if rule["move_to"] != "folder" || str_of(rule, "folder_account").is_empty() {
        for key in ["move_to", "folder", "folder_account"] {
            rule[key] = json!("");
        }
    }
    let kept: Vec<Value> = list(&rule["conditions"])
        .into_iter()
        .filter(|condition| {
            let field = str_of(condition, "field");
            !reads_body(&field) && field != "folder"
        })
        .collect();
    rule["conditions"] = json!(kept);
}

/// Why a rule can't be saved as it is.
fn problem(rule: &Value, scoped: bool) -> Option<String> {
    let accounts = texts(&rule["accounts"]);
    if scoped && accounts.is_empty() {
        return Some(fill_in("rules.selectedAccounts"));
    }
    let target = str_of(rule, "folder_account");
    if rule["sent"] == true
        && rule["move_to"] == "folder"
        && target != "local"
        && (accounts.is_empty() || accounts.contains(&target))
    {
        return Some(t("rules.sentMoveScope").to_string());
    }
    None
}

/// The rules as last read, and what shows them.
struct Page {
    w: std::rc::Weak<Window>,
    dialog: WeakSettingsDialog,
    page: adw::PreferencesPage,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    rules: RefCell<Vec<Value>>,
    status: RefCell<Value>,
    /// Each save replaces the whole list, so there is one at a time.
    saving: Cell<bool>,
    polling: Cell<bool>,
}

/// A rule carried along while it is dragged to another place.
#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "MeronDraggedRule")]
struct DraggedRule(String);

impl Window {
    // feature: rules.edit
    pub fn rules_page(self: &Rc<Self>, dialog: &SettingsDialog) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title(t("rules.title"))
            .name("rules")
            .icon_name("meron-rules-symbolic")
            .build();
        let this = Rc::new(Page {
            w: Rc::downgrade(self),
            dialog: dialog.downgrade(),
            page: page.clone(),
            groups: RefCell::default(),
            rules: RefCell::default(),
            status: RefCell::default(),
            saving: Cell::new(false),
            polling: Cell::new(false),
        });
        let loading = this.clone();
        glib::spawn_future_local(async move { loading.load().await });
        // The rows hold this weakly: it stays for as long as the page is shown.
        let kept = RefCell::new(Some(this));
        dialog.on_page_leave(move || {
            kept.take();
        });
        page
    }

    fn account_name(&self, id: &str) -> Option<String> {
        if id == "local" {
            return Some(t("accounts.local.name").into());
        }
        self.account(id)
            .map(|account| str_of(&account, "display_name"))
    }

    /// A folder of some account, as rules name it.
    fn target_text(&self, account: &str, folder: &str) -> String {
        match self.account_name(account) {
            Some(name) if self.accounts.borrow().len() > 1 => format!("{name} / {folder}"),
            _ => folder.to_string(),
        }
    }

    fn move_text(&self, rule: &Value) -> String {
        match str_of(rule, "move_to").as_str() {
            "archive" => t("notification.actionArchive").into(),
            "trash" => t("folders.roles.trash").into(),
            _ => self.target_text(&str_of(rule, "folder_account"), &str_of(rule, "folder")),
        }
    }

    /// What a rule does, on a line.
    fn actions_text(&self, rule: &Value) -> String {
        let mut parts = Vec::new();
        if rule["sent"] == true {
            parts.push(t("rules.sentMail").to_string());
        }
        parts.extend(timing_text(rule));
        let tags = texts(&rule["tags"]);
        if !tags.is_empty() {
            parts.push(tf("rules.summaryTags", &[("tags", &tags.join(", "))]));
        }
        if rule["mark_read"] == true {
            parts.push(t("notification.actionMarkRead").into());
        }
        if rule["star"] == true {
            parts.push(t("chat.star").into());
        }
        let copy = str_of(rule, "copy_folder");
        if !copy.is_empty() {
            parts.push(tf(
                "rules.summaryCopy",
                &[(
                    "folder",
                    &self.target_text(&str_of(rule, "copy_account"), &copy),
                )],
            ));
        }
        let forward = str_of(rule, "forward_to");
        if !forward.is_empty() {
            parts.push(tf("rules.summaryForward", &[("addresses", &forward)]));
        }
        if !str_of(rule, "move_to").is_empty() {
            parts.push(tf(
                "rules.summaryMove",
                &[("folder", &self.move_text(rule))],
            ));
        }
        parts.join(" · ")
    }

    /// Ask for a folder of any account: the account, then the folder.
    async fn choose_target(self: &Rc<Self>, title: &str) -> Option<(String, String)> {
        let accounts: Vec<(String, String)> = self
            .accounts
            .borrow()
            .iter()
            .filter(|account| !super::is_feeds(account))
            .map(|account| (str_of(account, "id"), str_of(account, "display_name")))
            .collect();
        let at = if accounts.len() > 1 {
            let names: Vec<String> = accounts.iter().map(|(_, name)| name.clone()).collect();
            ask::choose(
                &self.front(),
                title,
                t("settings.account.account"),
                &names,
                None,
                t("chats.next"),
            )
            .await?
        } else {
            0
        };
        let account = accounts.get(at)?.0.clone();
        let params = json!({ "account": account, "refresh": true });
        let listed = match self.core.call("folders.list", params).await {
            Ok(result) => list(&result["folders"]),
            Err(err) => {
                self.say_in_front(&because(t("mobile.status.loadFoldersFailed"), &err));
                return None;
            }
        };
        let rows: Vec<(String, String)> = folders::tree(&listed)
            .into_iter()
            .filter_map(|row| {
                let folder = row.folder?;
                let indent = "\u{2003}".repeat(row.depth);
                Some((str_of(&folder, "name"), format!("{indent}{}", row.leaf)))
            })
            .collect();
        let names: Vec<String> = rows.iter().map(|(_, name)| name.clone()).collect();
        let at = ask::choose(&self.front(), title, "", &names, None, t("buttons.select")).await?;
        Some((account, rows.get(at)?.0.clone()))
    }
}

impl Page {
    async fn load(self: &Rc<Self>) {
        let Some(w) = self.w.upgrade() else { return };
        let rules = w.core.call("mail.rules", json!({})).await;
        match rules {
            Ok(result) => {
                self.rules.replace(list(&result["rules"]));
            }
            Err(err) => {
                return w.say_in_front(&because(t("mobile.status.loadFailed"), &err));
            }
        }
        self.read_status().await;
        self.fill();
    }

    async fn read_status(self: &Rc<Self>) {
        let Some(w) = self.w.upgrade() else { return };
        if let Ok(status) = w.core.call("mail.ruleStatus", json!({})).await {
            self.status.replace(status);
        }
        self.poll();
    }

    /// Follow a run while it has work left, and the page is open.
    fn poll(self: &Rc<Self>) {
        let busy = self.status.borrow()["running"]
            .as_object()
            .is_some_and(|running| !running.is_empty());
        if !busy || self.polling.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(RUN_POLL).await;
            let Some(this) = this.upgrade() else { return };
            this.polling.set(false);
            if this.dialog.upgrade().is_none() {
                return;
            }
            Box::pin(this.read_status()).await;
            this.fill();
        });
    }

    /// Save `next` in place of the rules read. Whether it took; `Err` says
    /// what is wrong with a rule.
    async fn save(self: &Rc<Self>, next: Vec<Value>) -> Result<bool, String> {
        let Some(w) = self.w.upgrade() else {
            return Ok(false);
        };
        if self.saving.replace(true) {
            return Ok(false);
        }
        let expected = self.rules.borrow().clone();
        let params = json!({ "rules": next, "expected_rules": expected });
        let result = w.core.call("mail.setRules", params).await;
        self.saving.set(false);
        let done = match result {
            Ok(saved) => {
                self.rules.replace(list(&saved["rules"]));
                if saved["conflict"] == true {
                    w.say_in_front(t("rules.changedElsewhere"));
                    Ok(false)
                } else {
                    Ok(true)
                }
            }
            Err(err) => Err(err),
        };
        self.fill();
        done
    }

    /// The same for a change made in the list, which says what went wrong.
    fn save_quietly(self: &Rc<Self>, next: Vec<Value>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Err(err) = this.save(next).await
                && let Some(w) = this.w.upgrade()
            {
                w.say_in_front(&because(t("rules.importSaveFailed"), &err));
            }
        });
    }

    fn fill(self: &Rc<Self>) {
        let Some(w) = self.w.upgrade() else { return };
        for old in self.groups.take() {
            self.page.remove(&old);
        }
        let rules = self.rules.borrow().clone();
        let status = self.status.borrow().clone();
        let group = adw::PreferencesGroup::builder()
            .description(if rules.is_empty() {
                t("rules.empty")
            } else {
                t("rules.orderHint")
            })
            .build();
        for rule in &rules {
            group.add(&self.rule_row(&w, rule, &status));
        }
        let add = adw::ButtonRow::builder()
            .title(t("rules.add"))
            .start_icon_name("list-add-symbolic")
            .build();
        let this = Rc::downgrade(self);
        add.connect_activated(move |_| {
            if let Some(this) = this.upgrade() {
                this.edit(new_rule(), t("rules.add"));
            }
        });
        group.add(&add);
        let import = adw::ButtonRow::builder()
            .title(t("rules.import"))
            .start_icon_name("document-open-symbolic")
            .build();
        let this = Rc::downgrade(self);
        import.connect_activated(move |_| {
            if let Some(this) = this.upgrade() {
                this.import();
            }
        });
        group.add(&import);
        self.page.add(&group);
        let mut groups = vec![group];

        let log = list(&status["log"]);
        if !log.is_empty() {
            let activity = adw::PreferencesGroup::builder()
                .title(t("rules.activity"))
                .build();
            for entry in log.iter().take(ACTIVITY_SHOWN) {
                let subject = str_of(entry, "subject");
                let title = if subject.is_empty() {
                    tf(
                        "rules.activityRun",
                        &[("count", &entry["count"].as_i64().unwrap_or(0))],
                    )
                } else {
                    subject
                };
                let row = adw::ActionRow::builder()
                    .use_markup(false)
                    .title(title)
                    .title_lines(1)
                    .subtitle(str_of(entry, "detail"))
                    .build();
                if entry["failed"] == true {
                    row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
                }
                row.add_suffix(&super::label(
                    &long_date(entry["at"].as_i64().unwrap_or(0)),
                    &["dim-label", "caption"],
                ));
                activity.add(&row);
            }
            self.page.add(&activity);
            groups.push(activity);
        }
        self.groups.replace(groups);
    }

    fn rule_row(self: &Rc<Self>, w: &Rc<Window>, rule: &Value, status: &Value) -> adw::ActionRow {
        let id = str_of(rule, "id");
        let left = status["running"][&id].as_i64();
        let mut lines = vec![w.actions_text(rule)];
        if rule_title(rule) != conditions_text(rule) {
            lines.insert(0, conditions_text(rule));
        }
        if let Some(left) = left {
            lines.push(tf("rules.runLeft", &[("count", &left)]));
        }
        // Kept until edited, so it says what is wrong instead of becoming a
        // different rule.
        let lost = texts(&rule["accounts"])
            .into_iter()
            .chain([str_of(rule, "copy_account"), str_of(rule, "folder_account")])
            .any(|id| !id.is_empty() && w.account_name(&id).is_none());
        if lost {
            lines.push(t("rules.accountGone").into());
        }
        let failed = list(&status["log"])
            .into_iter()
            .find(|entry| entry["rule_id"] == rule["id"])
            .filter(|entry| entry["failed"] == true);
        if let Some(failed) = &failed {
            lines.push(because(t("rules.lastFailed"), &str_of(failed, "detail")));
        }
        let accounts: Vec<String> = texts(&rule["accounts"])
            .iter()
            .filter_map(|id| w.account_name(id))
            .collect();
        if !accounts.is_empty() {
            lines.push(format!(
                "{}: {}",
                t("rules.selectedAccounts"),
                accounts.join(", ")
            ));
        }
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(rule_title(rule))
            .title_lines(2)
            .subtitle(lines.join("\n"))
            .activatable(true)
            .build();
        let handle = gtk::Image::from_icon_name("list-drag-handle-symbolic");
        handle.add_css_class("dim-label");
        row.add_prefix(&handle);
        if lost || failed.is_some() {
            row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        }

        let on = gtk::Switch::builder()
            .active(rule["disabled"] != true)
            .valign(gtk::Align::Center)
            .tooltip_text(t("rules.enabled"))
            // One that lost its account can only be turned off.
            .sensitive(!(lost && rule["disabled"] == true))
            .build();
        let (this, switched) = (Rc::downgrade(self), id.clone());
        on.connect_active_notify(move |on| {
            if let Some(this) = this.upgrade() {
                let off = !on.is_active();
                this.change(&switched, |rule| rule["disabled"] = json!(off));
            }
        });
        row.add_suffix(&on);

        let run = |act: fn(&Rc<Page>, &Value)| -> Rc<dyn Fn()> {
            let (this, rule) = (Rc::downgrade(self), rule.clone());
            Rc::new(move || {
                if let Some(this) = this.upgrade() {
                    act(&this, &rule);
                }
            })
        };
        let mut choices: Vec<ask::Choice> = Vec::new();
        if left.is_some() {
            choices.push((
                "media-playback-stop-symbolic",
                t("rules.stop"),
                run(Page::stop),
            ));
        } else if rule["disabled"] != true {
            choices.push((
                "media-playback-start-symbolic",
                t("rules.run"),
                run(Page::run),
            ));
        }
        choices.push((
            "document-edit-symbolic",
            t("buttons.edit"),
            run(|this, rule| this.edit(rule.clone(), t("rules.edit"))),
        ));
        choices.push(("send-to-symbolic", t("common.share"), run(Page::share)));
        choices.push((
            "user-trash-symbolic",
            t("buttons.delete"),
            run(Page::delete),
        ));
        row.add_suffix(&ask::menu("view-more-symbolic", t("common.more"), choices));
        let editing = run(|this, rule| this.edit(rule.clone(), t("rules.edit")));
        row.connect_activated(move |_| editing());

        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        let carried = DraggedRule(id.clone());
        drag.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(&carried.to_value()))
        });
        let dragged = row.downgrade();
        drag.connect_drag_begin(move |source, _| {
            if let Some(row) = dragged.upgrade() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), 0, 0);
            }
        });
        row.add_controller(drag);
        let drop = gtk::DropTarget::new(DraggedRule::static_type(), gdk::DragAction::MOVE);
        let this = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let (Ok(DraggedRule(from)), Some(this)) = (value.get::<DraggedRule>(), this.upgrade())
            else {
                return false;
            };
            this.move_to(&from, &id)
        });
        row.add_controller(drop);
        row
    }

    fn at(&self, id: &str) -> Option<usize> {
        self.rules
            .borrow()
            .iter()
            .position(|rule| str_of(rule, "id") == id)
    }

    fn change(self: &Rc<Self>, id: &str, change: impl Fn(&mut Value)) {
        let mut next = self.rules.borrow().clone();
        if let Some(at) = self.at(id) {
            change(&mut next[at]);
            self.save_quietly(next);
        }
    }

    /// Put the rule `from` where `to` is.
    fn move_to(self: &Rc<Self>, from: &str, to: &str) -> bool {
        let (Some(from), Some(to)) = (self.at(from), self.at(to)) else {
            return false;
        };
        if from == to {
            return false;
        }
        let mut next = self.rules.borrow().clone();
        let rule = next.remove(from);
        next.insert(to, rule);
        self.save_quietly(next);
        true
    }

    fn share(self: &Rc<Self>, rule: &Value) {
        let (Some(w), rule) = (self.w.upgrade(), rule.clone()) else {
            return;
        };
        glib::spawn_future_local(async move {
            let params = json!({ "rule": rule });
            match w.core.call("mail.ruleSource", params).await {
                Ok(result) => {
                    w.window.clipboard().set_text(&str_of(&result, "source"));
                    w.say_in_front(t("rules.shareCopied"));
                }
                Err(err) => w.say_in_front(&because(t("rules.shareFailed"), &err)),
            }
        });
    }

    // feature: rules.delete
    fn delete(self: &Rc<Self>, rule: &Value) {
        let (this, rule) = (self.clone(), rule.clone());
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            let body = format!("{}\n\n{}", rule_title(&rule), t("rules.deleteConfirm"));
            if !ask::confirm(
                &w.front(),
                t("rules.delete"),
                &body,
                t("buttons.delete"),
                true,
            )
            .await
            {
                return;
            }
            let id = str_of(&rule, "id");
            let next = this.rules.borrow().clone();
            this.save_quietly(
                next.into_iter()
                    .filter(|rule| str_of(rule, "id") != id)
                    .collect(),
            );
        });
    }

    fn stop(self: &Rc<Self>, rule: &Value) {
        let (this, id) = (self.clone(), rule["id"].clone());
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            if let Err(err) = w.core.call("mail.stopRule", json!({ "id": id })).await {
                w.say_in_front(&plain(&err));
            }
            this.read_status().await;
            this.fill();
        });
    }

    // feature: rules.run
    /// Run a rule on the mail already here. It always asks: it can touch far
    /// more mail than a rule normally does.
    fn run(self: &Rc<Self>, rule: &Value) {
        let (this, rule) = (self.clone(), rule.clone());
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            let params = json!({ "id": rule["id"], "expected_rule": rule });
            let found = match w.core.call("mail.ruleMatches", params.clone()).await {
                Ok(found) => found,
                Err(err) => {
                    this.load().await;
                    return w.say_in_front(&because(t("rules.runFailed"), &err));
                }
            };
            let count = found["count"].as_u64().unwrap_or(0);
            let without = found["without_body"].as_u64().unwrap_or(0);
            let skipped = (without > 0).then(|| tf("rules.runWithoutBody", &[("count", &without)]));
            let (question, serious) = run_question(&rule, count);
            if count == 0 {
                let nothing = question.to_string();
                w.say_in_front(
                    &[Some(nothing), skipped]
                        .map(Option::unwrap_or_default)
                        .join(" "),
                );
                return;
            }
            let mut lines = vec![question];
            let folders = run_folders(&rule);
            if !folders.is_empty() {
                lines.push(tf("rules.runFolders", &[("folders", &folders.join(", "))]));
            }
            lines.extend(skipped);
            let title = t("mcp.approveRunRuleTitle");
            if !ask::confirm(
                &w.front(),
                title,
                &lines.join("\n"),
                t("rules.runAction"),
                serious,
            )
            .await
            {
                return;
            }
            match w.core.call("mail.runRule", params).await {
                Ok(started) => w.say_in_front(&tf(
                    "rules.runStarted",
                    &[("count", &started["count"].as_u64().unwrap_or(count))],
                )),
                Err(err) => w.say_in_front(&because(t("rules.runFailed"), &err)),
            }
            this.read_status().await;
            this.fill();
        });
    }

    /// Paste a rule someone shared, and look it over before it is saved, off.
    fn import(self: &Rc<Self>) {
        let source = gtk::TextView::builder()
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(9)
            .bottom_margin(9)
            .left_margin(9)
            .right_margin(9)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .min_content_height(200)
            .child(&source)
            .css_classes(["card"])
            .build();
        let group = adw::PreferencesGroup::builder()
            .description(t("rules.importPlaceholder"))
            .build();
        group.add(&scroll);
        let (this, buffer) = (self.clone(), source.buffer());
        let (dialog, _) =
            super::feeds::form(t("rules.import"), t("chats.next"), &[&group], move || {
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                let this = this.clone();
                async move {
                    let Some(w) = this.w.upgrade() else {
                        return Ok(());
                    };
                    let params = json!({ "source": text.as_str() });
                    let parsed = w.core.call("mail.parseRule", params).await;
                    let rule = parsed
                        .ok()
                        .and_then(|parsed| parsed["rules"].get(0).cloned());
                    let Some(rule) = rule else {
                        return Err(t("rules.importInvalid").into());
                    };
                    this.edit(rule, t("rules.import"));
                    Ok(())
                }
            });
        let over = self.dialog.upgrade();
        dialog.present(over.as_ref().map(|d| d.as_dialog()));
    }

    fn edit(self: &Rc<Self>, rule: Value, title: &str) {
        let (Some(w), Some(dialog)) = (self.w.upgrade(), self.dialog.upgrade()) else {
            return;
        };
        Editor::open(&w, self, &dialog, rule, title);
    }
}

/// What running a rule on existing mail asks, or says when there is none, and
/// whether it does what can't be taken back.
fn run_question(rule: &Value, count: u64) -> (String, bool) {
    let sent = rule["sent"] == true;
    if count == 0 {
        let none = if sent {
            t("rules.runSentNothing")
        } else {
            t("rules.runNothing")
        };
        return (none.to_string(), false);
    }
    let forward = str_of(rule, "forward_to");
    let removes = rule["move_to"] == "trash"
        || (rule["move_to"] == "folder" && !str_of(rule, "folder_account").is_empty());
    let question = if !sent && !forward.is_empty() {
        tf(
            "rules.runForwardConfirm",
            &[("addresses", &forward), ("count", &count)],
        )
    } else if !sent && rule["move_to"] == "trash" {
        tf("rules.runTrashConfirm", &[("count", &count)])
    } else if sent {
        tf("rules.runSentConfirm", &[("count", &count)])
    } else {
        tf("rules.runConfirm", &[("count", &count)])
    };
    (question, removes || (!sent && !forward.is_empty()))
}

/// The folders besides the Inbox that a run looks in: those its conditions
/// name.
fn run_folders(rule: &Value) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    if rule["sent"] == true {
        return found;
    }
    for condition in list(&rule["conditions"]) {
        let folder = str_of(&condition, "value").trim().to_string();
        if condition["field"] == "folder"
            && condition["negate"] != true
            && !folder.is_empty()
            && !folder.eq_ignore_ascii_case("inbox")
            && !found.contains(&folder)
        {
            found.push(folder);
        }
    }
    found
}

/// A rule being written, on a page of its own.
struct Editor {
    w: Rc<Window>,
    page: Rc<Page>,
    /// The rule as its rows have it now.
    rule: RefCell<Value>,
    /// Whether it runs on some accounts only; apart from the list of them,
    /// which starts empty and would mean all.
    scoped: Cell<bool>,
    timing: RefCell<String>,
    amount: RefCell<String>,
    unit: Cell<usize>,
    conditions: adw::PreferencesGroup,
    actions: adw::PreferencesGroup,
    timing_group: adw::PreferencesGroup,
    shown: RefCell<[Vec<gtk::Widget>; 2]>,
    /// The actions that have a row, some without a value yet.
    acting: RefCell<Vec<&'static str>>,
    banner: adw::Banner,
    save: gtk::Button,
}

/// Every action, in the order the rows show them.
const ACTIONS: &[(&str, Msg)] = &[
    ("tags", msg("rules.addTags")),
    ("mark_read", msg("notification.actionMarkRead")),
    ("star", msg("chat.star")),
    ("copy", msg("rules.copyTo")),
    ("forward", msg("rules.forwardTo")),
    ("move", msg("rules.moveTo")),
];

fn action_icon(action: &str) -> &'static str {
    match action {
        "tags" => "meron-tag-symbolic",
        "mark_read" => "meron-mail-read-symbolic",
        "star" => "starred-symbolic",
        "copy" => "edit-copy-symbolic",
        "forward" => "mail-forward-symbolic",
        _ => "go-jump-symbolic",
    }
}

fn has_action(rule: &Value, action: &str) -> bool {
    match action {
        "tags" => !list(&rule["tags"]).is_empty(),
        "copy" => !str_of(rule, "copy_folder").is_empty(),
        "forward" => !str_of(rule, "forward_to").trim().is_empty(),
        "move" => !str_of(rule, "move_to").is_empty(),
        flag => rule[flag] == true,
    }
}

fn clear_action(rule: &mut Value, action: &str) {
    match action {
        "tags" => rule["tags"] = json!([]),
        "copy" => {
            rule["copy_folder"] = json!("");
            rule["copy_account"] = json!("");
        }
        "forward" => rule["forward_to"] = json!(""),
        "move" => {
            for key in ["move_to", "folder", "folder_account"] {
                rule[key] = json!("");
            }
        }
        flag => rule[flag] = json!(false),
    }
}

impl Editor {
    fn open(
        w: &Rc<Window>,
        page: &Rc<Page>,
        dialog: &SettingsDialog,
        mut rule: Value,
        title: &str,
    ) {
        if rule["conditions"].as_array().is_none_or(Vec::is_empty) {
            rule["conditions"] = json!([]);
        }
        let (amount, unit) = split_delay(rule["delay_seconds"].as_i64().unwrap_or(0));
        let timing = timing_of(&rule).to_string();
        let this = Rc::new(Editor {
            w: w.clone(),
            page: page.clone(),
            scoped: Cell::new(!texts(&rule["accounts"]).is_empty()),
            amount: RefCell::new(if timing == "now" {
                String::new()
            } else {
                amount.to_string()
            }),
            timing: RefCell::new(timing),
            unit: Cell::new(unit),
            conditions: adw::PreferencesGroup::builder()
                .title(t("rules.when"))
                .build(),
            actions: adw::PreferencesGroup::builder()
                .title(t("rules.then"))
                .build(),
            timing_group: adw::PreferencesGroup::builder()
                .title(t("rules.timing"))
                .description(t("rules.timingHint"))
                .build(),
            shown: RefCell::default(),
            acting: RefCell::new(
                ACTIONS
                    .iter()
                    .map(|(action, _)| *action)
                    .filter(|action| has_action(&rule, action))
                    .collect(),
            ),
            banner: adw::Banner::new(""),
            save: gtk::Button::builder()
                .label(t("buttons.save"))
                .css_classes(["suggested-action"])
                .build(),
            rule: RefCell::new(rule),
        });
        let form = adw::PreferencesPage::new();
        form.add(&this.name_group());
        form.add(&this.scope_group());
        form.add(&this.conditions);
        this.fill_timing();
        form.add(&this.timing_group);
        form.add(&this.actions);
        this.fill_conditions();
        this.fill_actions();

        let header = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .build();
        header.pack_end(&this.save);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.add_top_bar(&this.banner);
        view.set_content(Some(&form));
        crate::forms::submit_on_shortcut(&view, &this.save);
        let sub = adw::NavigationPage::new(&view, title);
        // The page keeps the rule being written, and lets it go with itself.
        let (saving, shown, sub_weak) = (Rc::downgrade(&this), dialog.downgrade(), sub.downgrade());
        this.save.connect_clicked(move |_| {
            if let (Some(this), Some(dialog)) = (saving.upgrade(), shown.upgrade()) {
                this.submit(&dialog, sub_weak.upgrade());
            }
        });
        let kept = RefCell::new(Some(this.clone()));
        dialog.on_subpage_popped(&sub, move || {
            kept.take();
        });
        this.check();
        dialog.push_subpage(&sub);
    }

    /// Change the rule, and see whether it can be saved.
    fn set(&self, key: &str, value: Value) {
        self.rule.borrow_mut()[key] = value;
        self.check();
    }

    /// When it runs. Sent mail is acted on at once.
    fn timing(&self) -> String {
        if self.rule.borrow()["sent"] == true {
            return "now".into();
        }
        self.timing.borrow().clone()
    }

    fn delay(&self) -> Option<i64> {
        if self.timing() == "now" {
            return Some(0);
        }
        delay_of(&self.amount.borrow(), self.unit.get())
    }

    fn check(&self) {
        let wrong = problem(&self.rule.borrow(), self.scoped.get());
        let wrong = wrong.or(self.delay().is_none().then(|| fill_in("rules.wait")));
        self.save.set_sensitive(wrong.is_none());
        self.banner.set_revealed(wrong.is_some());
        self.banner.set_title(&wrong.unwrap_or_default());
    }

    /// A row to choose among `names`, starting at `at`.
    fn choice(
        self: &Rc<Self>,
        title: &str,
        names: &[&str],
        at: usize,
        picked: impl Fn(&Rc<Editor>, usize) + 'static,
    ) -> adw::ComboRow {
        let row = adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(names))
            .selected(at as u32)
            .build();
        let this = Rc::downgrade(self);
        row.connect_selected_notify(move |row| {
            if let Some(this) = this.upgrade() {
                picked(&this, row.selected() as usize);
            }
        });
        row
    }

    /// What the user calls it.
    fn name_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let name = adw::EntryRow::builder()
            .title(t("rules.name"))
            .text(str_of(&self.rule.borrow(), "name"))
            .build();
        let optional = super::label(t("rules.namePlaceholder"), &["dim-label"]);
        optional.set_visible(name.text().is_empty());
        name.add_suffix(&optional);
        let this = Rc::downgrade(self);
        name.connect_changed(move |name| {
            optional.set_visible(name.text().is_empty());
            if let Some(this) = this.upgrade() {
                this.set("name", json!(name.text().trim()));
            }
        });
        let group = adw::PreferencesGroup::new();
        group.add(&name);
        group
    }

    /// Which mail, of which accounts.
    fn scope_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let sent = self.rule.borrow()["sent"] == true;
        let hint = t("rules.sentHint");
        let names = [t("rules.direction.received"), t("rules.direction.sent")];
        let direction = self.choice(
            t("rules.direction"),
            &names,
            sent as usize,
            |this, picked| {
                if picked == 1 {
                    for_sent(&mut this.rule.borrow_mut());
                    let rule = this.rule.borrow().clone();
                    this.acting.borrow_mut().retain(|action| {
                        has_action(&rule, action) || matches!(*action, "tags" | "copy")
                    });
                } else {
                    this.rule.borrow_mut()["sent"] = json!(false);
                }
                this.timing_group.set_visible(picked == 0);
                this.fill_conditions();
                this.fill_actions();
                this.check();
            },
        );
        direction.set_subtitle(if sent { hint } else { "" });
        direction.connect_selected_notify(move |row| {
            row.set_subtitle(if row.selected() == 1 { hint } else { "" });
        });
        group.add(&direction);

        let accounts: Vec<Value> = self
            .w
            .accounts
            .borrow()
            .iter()
            .filter(|account| super::compose::sendable(account))
            .cloned()
            .collect();
        if accounts.len() < 2 && !self.scoped.get() {
            return group;
        }
        let scope = adw::ExpanderRow::builder()
            .title(t("rules.selectedAccounts"))
            .show_enable_switch(true)
            .enable_expansion(self.scoped.get())
            .expanded(self.scoped.get())
            .build();
        let this = Rc::downgrade(self);
        scope.connect_enable_expansion_notify(move |scope| {
            if let Some(this) = this.upgrade() {
                this.scoped.set(scope.enables_expansion());
                this.check();
            }
        });
        let chosen = texts(&self.rule.borrow()["accounts"]);
        for account in &accounts {
            let id = str_of(account, "id");
            let check = gtk::CheckButton::builder()
                .active(chosen.contains(&id))
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(str_of(account, "display_name"))
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            let this = Rc::downgrade(self);
            check.connect_toggled(move |check| {
                let Some(this) = this.upgrade() else { return };
                let mut chosen = texts(&this.rule.borrow()["accounts"]);
                chosen.retain(|known| *known != id);
                if check.is_active() {
                    chosen.push(id.clone());
                }
                this.set("accounts", json!(chosen));
            });
            scope.add_row(&row);
        }
        group.add(&scope);
        group
    }

    fn fill_timing(self: &Rc<Self>) {
        let group = &self.timing_group;
        group.set_visible(self.rule.borrow()["sent"] != true);
        let at = TIMINGS
            .iter()
            .position(|(timing, _)| *timing == *self.timing.borrow())
            .unwrap_or(0);
        let names: Vec<&str> = TIMINGS.iter().map(|(_, name)| name.t()).collect();
        let amount = adw::EntryRow::builder()
            .title(t("rules.wait"))
            .input_purpose(gtk::InputPurpose::Number)
            .text(self.amount.borrow().as_str())
            .visible(at > 0)
            .build();
        let units: Vec<&str> = UNITS.iter().map(|(name, _)| name.t()).collect();
        let unit = gtk::DropDown::from_strings(&units);
        unit.set_selected(self.unit.get() as u32);
        unit.set_valign(gtk::Align::Center);
        amount.add_suffix(&unit);
        let this = Rc::downgrade(self);
        amount.connect_changed(move |amount| {
            if let Some(this) = this.upgrade() {
                this.amount.replace(amount.text().to_string());
                this.check();
            }
        });
        let this = Rc::downgrade(self);
        let (entry, choice) = (amount.clone(), unit.clone());
        unit.connect_selected_notify(move |unit| {
            if let Some(this) = this.upgrade() {
                this.unit.set(unit.selected() as usize);
                this.check();
            }
        });
        let when = self.choice(t("rules.runAction"), &names, at, move |this, picked| {
            let timing = TIMINGS.get(picked).map_or("now", |(timing, _)| timing);
            this.timing.replace(timing.to_string());
            entry.set_visible(timing != "now");
            // A usual amount to start from, rather than none.
            if timing != "now" && entry.text().is_empty() {
                let (amount, unit) = if timing == "age" { ("30", 2) } else { ("5", 0) };
                choice.set_selected(unit);
                entry.set_text(amount);
            }
            this.check();
        });
        group.add(&when);
        group.add(&amount);
    }

    fn change_condition(&self, at: usize, change: impl FnOnce(&mut Value)) {
        if let Some(condition) = self.rule.borrow_mut()["conditions"].get_mut(at) {
            change(condition);
        }
    }

    fn show_hints(&self) {
        let conditions = list(&self.rule.borrow()["conditions"]);
        self.conditions.set_description(Some(&hints(&conditions)));
    }

    fn fill_conditions(self: &Rc<Self>) {
        self.show_hints();
        let group = &self.conditions;
        for old in std::mem::take(&mut self.shown.borrow_mut()[0]) {
            group.remove(&old);
        }
        let (conditions, any, sent) = {
            let rule = self.rule.borrow();
            (
                list(&rule["conditions"]),
                rule["match_any"] == true,
                rule["sent"] == true,
            )
        };
        let mut shown: Vec<gtk::Widget> = Vec::new();
        if conditions.len() > 1 {
            let names = [t("rules.match.all"), t("rules.match.any")];
            let row = self.choice(t("rules.match"), &names, any as usize, |this, picked| {
                this.set("match_any", json!(picked == 1));
            });
            shown.push(row.upcast());
        }
        for (at, condition) in conditions.iter().enumerate() {
            shown.push(self.condition_row(at, condition, sent).upcast());
        }
        let add = adw::ButtonRow::builder()
            .title(t("rules.addCondition"))
            .start_icon_name("list-add-symbolic")
            .build();
        let this = Rc::downgrade(self);
        add.connect_activated(move |_| {
            let Some(this) = this.upgrade() else { return };
            if let Some(conditions) = this.rule.borrow_mut()["conditions"].as_array_mut() {
                conditions.push(blank_condition());
            }
            this.fill_conditions();
        });
        shown.push(add.upcast());
        for row in &shown {
            group.add(row);
        }
        self.shown.borrow_mut()[0] = shown;
    }

    /// A condition: what to look at, how to compare it, and with what.
    fn condition_row(self: &Rc<Self>, at: usize, condition: &Value, sent: bool) -> gtk::ListBoxRow {
        let field = str_of(condition, "field");
        let mut fields: Vec<(&str, &str)> = FIELDS
            .iter()
            .map(|(field, name)| (*field, name.t()))
            .filter(|(field, _)| !sent || !(reads_body(field) || *field == "folder"))
            .collect();
        if field == "words" {
            fields.push(("words", t("kanban.actions.search")));
        }
        let names: Vec<&str> = fields.iter().map(|(_, name)| *name).collect();
        let what = gtk::DropDown::from_strings(&names);
        what.set_tooltip_text(Some(t("rules.field")));
        let picked = fields.iter().position(|(known, _)| *known == field);
        what.set_selected(picked.unwrap_or(0) as u32);
        let known: Vec<String> = fields.iter().map(|(field, _)| field.to_string()).collect();
        let this = Rc::downgrade(self);
        what.connect_selected_notify(move |what| {
            let (Some(this), Some(field)) =
                (this.upgrade(), known.get(what.selected() as usize).cloned())
            else {
                return;
            };
            this.change_condition(at, |condition| {
                // What doesn't apply to the new field goes.
                if !is_text(&field) {
                    condition["regex"] = json!(false);
                    condition["ignore_accents"] = json!(false);
                }
                if !reads_body(&field) {
                    condition["skip_quoted"] = json!(false);
                }
                if !is_valued(&field) {
                    condition["value"] = json!("");
                }
                condition["field"] = json!(field);
            });
            // Not from within the choice being made, which this replaces.
            glib::idle_add_local_once(move || this.fill_conditions());
        });

        let comparisons: &[&str] = if is_text(&field) {
            &[
                t("rules.op.contains"),
                t("rules.op.notContains"),
                t("rules.op.matches"),
                t("rules.op.notMatches"),
            ]
        } else if field == "words" {
            &[t("rules.op.matches"), t("rules.op.notMatches")]
        } else if is_valued(&field) {
            &[t("rules.op.is"), t("rules.op.isNot")]
        } else {
            &[t("rules.op.yes"), t("rules.op.no")]
        };
        let how = gtk::DropDown::from_strings(comparisons);
        how.set_tooltip_text(Some(t("rules.op")));
        let regex = condition["regex"] == true && is_text(&field);
        how.set_selected(u32::from(regex) * 2 + u32::from(condition["negate"] == true));
        let this = Rc::downgrade(self);
        how.connect_selected_notify(move |how| {
            if let Some(this) = this.upgrade() {
                this.change_condition(at, |condition| {
                    condition["negate"] = json!(how.selected() % 2 == 1);
                    condition["regex"] = json!(how.selected() >= 2);
                });
                this.show_hints();
            }
        });

        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(t("rules.removeCondition"))
            .css_classes(["flat", "circular"])
            .build();
        let this = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            if let Some(conditions) = this.rule.borrow_mut()["conditions"].as_array_mut()
                && at < conditions.len()
            {
                conditions.remove(at);
            }
            glib::idle_add_local_once(move || this.fill_conditions());
        });
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        what.set_hexpand(true);
        top.append(&what);
        top.append(&how);
        top.append(&remove);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_margin_top(9);
        content.set_margin_bottom(9);
        content.set_margin_start(9);
        content.set_margin_end(9);
        content.append(&top);
        if is_valued(&field) {
            let value = gtk::Entry::builder()
                .text(str_of(condition, "value"))
                .placeholder_text(match field.as_str() {
                    "folder" => t("folders.namePlaceholder"),
                    "tag" => t("rules.field.tag"),
                    field if is_address(field) => t("composer.placeholders.recipient"),
                    _ => t("composer.link.text"),
                })
                .hexpand(true)
                .build();
            let this = Rc::downgrade(self);
            value.connect_changed(move |value| {
                if let Some(this) = this.upgrade() {
                    let text = value.text();
                    this.change_condition(at, |condition| {
                        condition["value"] = json!(text.as_str());
                    });
                }
            });
            if is_address(&field) {
                // Once typed, as a name can go on past a comma.
                let left = gtk::EventControllerFocus::new();
                let (this, entry) = (Rc::downgrade(self), value.downgrade());
                left.connect_leave(move |_| {
                    let (Some(this), Some(entry)) = (this.upgrade(), entry.upgrade()) else {
                        return;
                    };
                    let condition = this.rule.borrow()["conditions"][at].clone();
                    let bare = str_of(&with_bare_addresses(condition), "value");
                    if bare != entry.text() {
                        entry.set_text(&bare);
                    }
                });
                value.add_controller(left);
            }
            content.append(&value);
        }
        let options = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        for (key, name, fits) in [
            ("ignore_accents", t("rules.ignoreAccents"), is_text(&field)),
            ("skip_quoted", t("rules.skipQuoted"), reads_body(&field)),
        ] {
            if !fits {
                continue;
            }
            let check = gtk::CheckButton::builder()
                .label(name)
                .active(condition[key] == true)
                .build();
            let this = Rc::downgrade(self);
            check.connect_toggled(move |check| {
                if let Some(this) = this.upgrade() {
                    this.change_condition(at, |condition| {
                        condition[key] = json!(check.is_active());
                    });
                }
            });
            options.append(&check);
        }
        if options.first_child().is_some() {
            content.append(&options);
        }
        gtk::ListBoxRow::builder()
            .child(&content)
            .activatable(false)
            .build()
    }

    fn fill_actions(self: &Rc<Self>) {
        let group = &self.actions;
        for old in std::mem::take(&mut self.shown.borrow_mut()[1]) {
            group.remove(&old);
        }
        let sent = self.rule.borrow()["sent"] == true;
        let possible: Vec<(&'static str, &'static str)> = ACTIONS
            .iter()
            .map(|(action, name)| (*action, name.t()))
            .filter(|(action, _)| !sent || !matches!(*action, "mark_read" | "forward"))
            .collect();
        let acting = self.acting.borrow().clone();
        let mut shown: Vec<gtk::Widget> = Vec::new();
        for (action, name) in &possible {
            if acting.contains(action) {
                shown.push(self.action_row(action, name));
            }
        }
        let addable: Vec<ask::Choice> = possible
            .iter()
            .filter(|(action, _)| !acting.contains(action))
            .map(|(action, name)| {
                let (this, action) = (Rc::downgrade(self), *action);
                let run: Rc<dyn Fn()> = Rc::new(move || {
                    if let Some(this) = this.upgrade() {
                        this.add_action(action);
                    }
                });
                (action_icon(action), *name, run)
            })
            .collect();
        if !addable.is_empty() {
            let row = adw::ActionRow::builder()
                .title(t("rules.addAction"))
                .build();
            let menu = ask::menu("list-add-symbolic", t("rules.addAction"), addable);
            row.add_suffix(&menu);
            row.set_activatable_widget(Some(&menu));
            shown.push(row.upcast());
        }
        for row in &shown {
            group.add(row);
        }
        self.shown.borrow_mut()[1] = shown;
    }

    fn add_action(self: &Rc<Self>, action: &'static str) {
        self.acting.borrow_mut().push(action);
        // These have no value: the row is the action.
        if matches!(action, "mark_read" | "star") {
            self.set(action, json!(true));
        }
        self.fill_actions();
        if matches!(action, "copy" | "move") {
            self.pick_target(action);
        }
    }

    fn action_row(self: &Rc<Self>, action: &'static str, name: &str) -> gtk::Widget {
        let rule = self.rule.borrow().clone();
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(t("rules.removeAction"))
            .valign(gtk::Align::Center)
            .css_classes(["flat", "circular"])
            .build();
        let this = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            let Some(this) = this.upgrade() else { return };
            clear_action(&mut this.rule.borrow_mut(), action);
            this.acting.borrow_mut().retain(|shown| *shown != action);
            this.check();
            glib::idle_add_local_once(move || this.fill_actions());
        });
        if matches!(action, "tags" | "forward") {
            let text = if action == "tags" {
                texts(&rule["tags"]).join(", ")
            } else {
                str_of(&rule, "forward_to")
            };
            let entry = adw::EntryRow::builder()
                .title(if action == "tags" {
                    t("rules.tags")
                } else {
                    name
                })
                .text(text)
                .build();
            entry.add_suffix(&remove);
            if action == "forward" {
                entry.set_tooltip_text(Some(t("rules.forwardHint")));
                self.w.suggest_recipients(&entry, String::new, None);
            }
            let this = Rc::downgrade(self);
            entry.connect_changed(move |entry| {
                let Some(this) = this.upgrade() else { return };
                if action == "forward" {
                    let text = entry.text();
                    this.set("forward_to", json!(text.trim().trim_end_matches(',')));
                    return;
                }
                let tags: Vec<String> = entry
                    .text()
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_string)
                    .collect();
                this.set("tags", json!(tags));
            });
            return entry.upcast();
        }
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(name)
            .build();
        if matches!(action, "copy" | "move") {
            let target = if !has_action(&rule, action) {
                t("rules.chooseFolder").to_string()
            } else if action == "copy" {
                self.w.target_text(
                    &str_of(&rule, "copy_account"),
                    &str_of(&rule, "copy_folder"),
                )
            } else {
                self.w.move_text(&rule)
            };
            if action == "move" {
                let local = rule["folder_account"] == "local";
                row.set_subtitle(if rule["move_to"] == "trash" {
                    if list(&rule["conditions"]).iter().any(is_set) {
                        t("rules.trashHint")
                    } else {
                        t("rules.trashAllHint")
                    }
                } else if rule["move_to"] == "folder" && local {
                    t("rules.localMoveHint")
                } else if rule["sent"] == true && rule["move_to"] == "folder" {
                    t("rules.sentMoveHint")
                } else {
                    ""
                });
            }
            let target = super::label(&target, &["dim-label"]);
            row.add_suffix(&target);
            row.set_activatable(true);
            let this = Rc::downgrade(self);
            row.connect_activated(move |_| {
                if let Some(this) = this.upgrade() {
                    this.pick_target(action);
                }
            });
        }
        row.add_suffix(&remove);
        row.upcast()
    }

    /// Ask where to copy or move to.
    fn pick_target(self: &Rc<Self>, action: &'static str) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let title = if action == "copy" {
                t("rules.copyTo")
            } else {
                t("rules.moveTo")
            };
            if action == "move" && this.rule.borrow()["sent"] != true {
                let names = [
                    t("notification.actionArchive"),
                    t("folders.roles.trash"),
                    t("sync.folder.choose"),
                ]
                .map(String::from);
                let picked = ask::choose(
                    &this.w.front(),
                    title,
                    "",
                    &names,
                    None,
                    t("buttons.select"),
                )
                .await;
                match picked {
                    Some(at @ (0 | 1)) => {
                        {
                            let mut rule = this.rule.borrow_mut();
                            clear_action(&mut rule, "move");
                            rule["move_to"] = json!(["archive", "trash"][at]);
                        }
                        this.check();
                        return this.fill_actions();
                    }
                    Some(_) => {}
                    None => return,
                }
            }
            let Some((account, folder)) = this.w.choose_target(title).await else {
                return;
            };
            {
                let mut rule = this.rule.borrow_mut();
                if action == "copy" {
                    rule["copy_account"] = json!(account);
                    rule["copy_folder"] = json!(folder);
                } else {
                    rule["move_to"] = json!("folder");
                    rule["folder_account"] = json!(account);
                    rule["folder"] = json!(folder);
                }
            }
            this.check();
            this.fill_actions();
        });
    }

    fn submit(self: &Rc<Self>, dialog: &SettingsDialog, sub: Option<adw::NavigationPage>) {
        let Some(delay) = self.delay() else { return };
        let mut rule = self.rule.borrow().clone();
        let timing = self.timing();
        rule["trigger"] = json!(if timing == "now" { "arrival" } else { &timing });
        rule["delay_seconds"] = json!(delay);
        let set: Vec<Value> = list(&rule["conditions"])
            .into_iter()
            .filter(is_set)
            .map(with_bare_addresses)
            .collect();
        rule["conditions"] = json!(set);
        // An account that was removed is no choice to keep.
        let accounts: Vec<String> = texts(&rule["accounts"])
            .into_iter()
            .filter(|id| self.scoped.get() && self.w.account(id).is_some())
            .collect();
        if self.scoped.get() && accounts.is_empty() {
            self.banner.set_title(&fill_in("rules.selectedAccounts"));
            self.banner.set_revealed(true);
            return;
        }
        rule["accounts"] = json!(accounts);
        let id = str_of(&rule, "id");
        let mut next = self.page.rules.borrow().clone();
        match self.page.at(&id).filter(|_| !id.is_empty()) {
            Some(at) => {
                // Editing doesn't turn a rule on or off.
                rule["disabled"] = next[at]["disabled"].clone();
                next[at] = rule;
            }
            None => {
                rule["id"] = json!("");
                next.push(rule);
            }
        }
        self.save.set_sensitive(false);
        let (this, dialog, sub) = (
            self.clone(),
            dialog.downgrade(),
            sub.map(|page| page.downgrade()),
        );
        glib::spawn_future_local(async move {
            let saved = this.page.save(next).await;
            this.save.set_sensitive(true);
            match saved {
                Ok(true) => {
                    if let (Some(dialog), Some(sub)) =
                        (dialog.upgrade(), sub.and_then(|page| page.upgrade()))
                    {
                        dialog.pop_subpage_if(&sub);
                    }
                }
                Ok(false) => {
                    this.banner.set_title(t("rules.editConflict"));
                    this.banner.set_revealed(true);
                }
                Err(err) => {
                    // The core says what is wrong with a pattern.
                    let text = match err.split_once("pattern is invalid: ") {
                        Some((_, why)) => because(t("rules.invalidPattern"), &why.trim()),
                        None => t("rules.invalid").into(),
                    };
                    this.banner.set_title(&text);
                    this.banner.set_revealed(true);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delay_is_said_in_its_largest_unit() {
        assert_eq!(split_delay(0), (0, 0));
        assert_eq!(split_delay(300), (5, 0));
        assert_eq!(split_delay(7200), (2, 1));
        assert_eq!(split_delay(30 * 86400), (30, 2));
        assert_eq!(delay_of("1.5", 1), Some(5400));
        assert_eq!(delay_of("", 0), None);
        assert_eq!(delay_of("-1", 0), None);
        assert_eq!(delay_of("99999", 2), None);
    }

    #[test]
    fn sums_a_rule_up() {
        let mut rule = new_rule();
        assert_eq!(conditions_text(&rule), "All mail");
        rule["conditions"] = json!([
            { "field": "from", "value": "bob@example.org" },
            { "field": "subject", "value": "^re", "regex": true, "negate": true },
            { "field": "attachment", "value": "" },
        ]);
        assert_eq!(
            conditions_text(&rule),
            "From: bob@example.org · not Subject: /^re/ · Has attachment"
        );
        rule["match_any"] = json!(true);
        assert!(conditions_text(&rule).starts_with("Any of: "));
        rule["trigger"] = json!("age");
        rule["delay_seconds"] = json!(86400);
        assert_eq!(timing_text(&rule).unwrap(), "Older than 1 day");
    }

    #[test]
    fn a_rule_goes_by_its_name_if_it_has_one() {
        let mut rule = new_rule();
        assert_eq!(rule_title(&rule), "All mail");
        rule["name"] = json!("Bills");
        assert_eq!(rule_title(&rule), "Bills");
    }

    #[test]
    fn a_condition_takes_addresses_without_their_names() {
        assert_eq!(bare_addresses("Ann <ann@x.org>"), "ann@x.org");
        assert_eq!(
            bare_addresses("bob@x.org, Lee, Ann <Ann@x.org>, shop"),
            "bob@x.org, Ann@x.org, shop"
        );
        assert_eq!(bare_addresses("\"Lee, Ann\" <ann@x.org>"), "ann@x.org");
        // What has none to take stays as it was typed.
        for typed in ["x.org,  lee", "Ann <ann", "Ann <ann>", "ann@x.org, "] {
            assert_eq!(bare_addresses(typed), typed);
        }
        let pattern = json!({ "field": "to", "value": "Ann <ann@x.org>", "regex": true });
        assert_eq!(with_bare_addresses(pattern.clone()), pattern);
    }

    #[test]
    fn hints_fit_the_conditions() {
        let of = |field: &str, regex: bool| hints(&[json!({ "field": field, "regex": regex })]);
        assert_eq!(hints(&[]), t("rules.queryHint"));
        assert_eq!(of("unread", false), t("rules.queryHint"));
        assert!(of("subject", false).contains(t("rules.valuesHint")));
        assert!(of("to", false).contains(t("rules.toHint")));
        let pattern = of("participant", true);
        assert!(pattern.contains(t("rules.participantHint")));
        assert!(pattern.contains(t("rules.patternHint")));
        assert!(!pattern.contains(t("rules.valuesHint")));
    }

    #[test]
    fn a_rule_for_sent_mail_drops_what_it_cannot_do() {
        let mut rule = new_rule();
        rule["conditions"] =
            json!([{ "field": "body", "value": "x" }, { "field": "to", "value": "y" }]);
        rule["mark_read"] = json!(true);
        rule["move_to"] = json!("trash");
        for_sent(&mut rule);
        assert_eq!(list(&rule["conditions"]).len(), 1);
        assert_eq!(rule["mark_read"], false);
        assert_eq!(rule["move_to"], "");
        // Mail only leaves the accounts chosen, for another.
        rule["move_to"] = json!("folder");
        rule["folder_account"] = json!("a");
        assert!(problem(&rule, false).is_some());
        rule["accounts"] = json!(["b"]);
        assert!(problem(&rule, true).is_none());
        rule["accounts"] = json!(["a"]);
        assert!(problem(&rule, true).is_some());
    }

    #[test]
    fn a_run_says_what_it_touches() {
        let mut rule = new_rule();
        assert!(!run_question(&rule, 3).1);
        rule["move_to"] = json!("trash");
        assert!(run_question(&rule, 3).1);
        rule["conditions"] = json!([{ "field": "folder", "value": "Work" }, { "field": "folder", "value": "INBOX" }]);
        assert_eq!(run_folders(&rule), ["Work"]);
    }
}
