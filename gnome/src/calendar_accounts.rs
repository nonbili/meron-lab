//! The Calendars page of Preferences: how events alert, where accepted
//! invitations go, and the accounts whose calendars and tasks sync, on a
//! CalDAV server or with Google, as in Meron.

use super::dav::{self, CALENDARS};
use super::events::{ALERT_DAYS, ALERT_MINUTES, NO_ALERT, alert_label};
use super::i18n::{because, fill_in, t, tf};
use super::settings::SettingsDialog;
use super::{Window, ask, feeds, str_of};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

/// A colour as calendars keep it: "#1a5fb4".
fn hex(color: &gdk::RGBA) -> String {
    let part = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        part(color.red()),
        part(color.green()),
        part(color.blue())
    )
}

struct Page {
    w: Weak<Window>,
    page: glib::WeakRef<adw::PreferencesPage>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    /// The accounts folded open, kept so as the page is made anew.
    open: Rc<RefCell<HashSet<String>>>,
    /// The accounts whose new name is typed and not applied. A sync ending
    /// meanwhile leaves the page as it is, to be read again after.
    naming: RefCell<HashSet<String>>,
    behind: Cell<bool>,
}

impl Window {
    pub fn calendars_page(self: &Rc<Self>, dialog: &SettingsDialog) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder()
            .title(t("calendar.calendars"))
            .name("calendars")
            .icon_name("x-office-calendar-symbolic")
            .build();
        let shown = adw::PreferencesGroup::new();
        for (title, hint, key, on) in [
            (
                t("calendar.title"),
                "",
                crate::prefs::CALENDAR,
                self.prefs.calendar(),
            ),
            (
                t("tasks.title"),
                t("settings.tasks.enableHint"),
                crate::prefs::TASKS,
                self.prefs.tasks(),
            ),
        ] {
            shown.add(&self.pref_switch(title, hint, key, on));
        }
        page.add(&shown);
        let this = Rc::new(Page {
            w: Rc::downgrade(self),
            page: page.downgrade(),
            groups: RefCell::default(),
            open: Rc::default(),
            naming: RefCell::default(),
            behind: Cell::new(false),
        });
        this.load();
        // Read again as accounts sync, for as long as the dialog is open.
        let weak = Rc::downgrade(&this);
        self.calendar_accounts_changed
            .replace(Some(Rc::new(move || {
                if let Some(this) = weak.upgrade() {
                    this.load_unless_naming();
                }
            })));
        let (kept, w) = (RefCell::new(Some(this)), Rc::downgrade(self));
        dialog.on_page_leave(move || {
            kept.take();
            if let Some(w) = w.upgrade() {
                w.calendar_accounts_changed.take();
            }
        });
        page
    }

    /// Calendar or contacts accounts changed, here or by syncing.
    pub fn dav_changed(&self) {
        for page in [
            &self.calendar_accounts_changed,
            &self.contact_accounts_changed,
        ] {
            let changed = page.borrow().clone();
            if let Some(changed) = changed {
                changed();
            }
        }
    }
}

impl Page {
    fn load(self: &Rc<Self>) {
        self.read(true);
    }

    fn load_unless_naming(self: &Rc<Self>) {
        self.read(false);
    }

    fn read(self: &Rc<Self>, whatever_is_typed: bool) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            let wanted = json!({ "keys": [
                "reminder_lead_minutes",
                "reminder_all_day_days",
                "auto_add_invites",
                "invite_calendar",
            ] });
            let read = async {
                let prefs = w.core.call("app.prefsGet", wanted).await?;
                let accounts = w.core.call("caldav.accounts", json!({})).await?;
                let tasks = w.core.call("googleTasks.accounts", json!({})).await?;
                Ok::<_, String>((prefs, accounts, tasks))
            };
            let (prefs, accounts, tasks) = match read.await {
                Ok(read) => read,
                Err(err) => {
                    w.say_in_front(&because(t("settings.calendars.loadFailed"), &err));
                    return;
                }
            };
            w.read_calendars().await;
            let Some(page) = this.page.upgrade() else {
                return;
            };
            if !whatever_is_typed && !this.naming.borrow().is_empty() {
                this.behind.set(true);
                return;
            }
            this.behind.set(false);
            this.naming.borrow_mut().clear();
            for group in this.groups.take() {
                page.remove(&group);
            }
            let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
            let accounts = list(&accounts["accounts"]);
            let tasks = list(&tasks["accounts"]);
            let mut groups = vec![this.defaults(&w, &prefs["prefs"])];
            if w.core.offers("caldav.add") {
                groups.push(this.accounts(&w, &accounts, &tasks));
                groups.push(w.online_dav_accounts(&CALENDARS, accounts, this.reload()));
            }
            for group in &groups {
                page.add(group);
            }
            this.groups.replace(groups);
        });
    }

    fn reload(self: &Rc<Self>) -> Rc<dyn Fn()> {
        let this = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(this) = this.upgrade() {
                this.load();
                if let Some(w) = this.w.upgrade() {
                    w.calendar_changed();
                    w.tasks_changed();
                }
            }
        })
    }

    fn defaults(&self, w: &Rc<Window>, prefs: &Value) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("mobile.ios.widgetAgendaEvents"))
            .build();
        let alert = |title: &str, key: &'static str, leads: &[i64], usual: i64, all_day: bool| {
            let now = prefs[key].as_i64().unwrap_or(usual);
            let mut values = vec![NO_ALERT];
            values.extend(leads);
            if !values.contains(&now) {
                values.push(now);
            }
            let names: Vec<String> = values
                .iter()
                .map(|lead| alert_label(*lead, all_day))
                .collect();
            let at = values.iter().position(|lead| *lead == now).unwrap_or(0);
            let w = Rc::downgrade(w);
            ask::combo(
                title,
                t("settings.calendar.reminderLeadHint"),
                &names,
                at,
                move |picked| {
                    let (w, value) = (w.upgrade(), json!(values[picked]));
                    async move {
                        match w {
                            Some(w) => w.set_pref(key, value).await,
                            None => false,
                        }
                    }
                },
            )
        };
        group.add(&alert(
            t("settings.calendar.reminderLead"),
            "reminder_lead_minutes",
            &ALERT_MINUTES,
            10,
            false,
        ));
        group.add(&alert(
            t("settings.calendar.allDayAlert"),
            "reminder_all_day_days",
            &ALERT_DAYS,
            0,
            true,
        ));
        group.add(&w.pref_switch(
            t("settings.calendar.weekNumbers"),
            "",
            crate::prefs::WEEK_NUMBERS,
            w.prefs.week_numbers(),
        ));
        let (ids, names) = w.calendars_to_write();
        let chosen = w.prefs.default_calendar();
        let mut defaults = vec![String::new()];
        let mut called = vec![t("settings.calendar.lastUsedCalendar").to_string()];
        for (id, name) in ids.iter().zip(&names) {
            defaults.push(if id.is_empty() {
                super::calendars::LOCAL.to_string()
            } else {
                id.clone()
            });
            called.push(name.clone());
        }
        // One since removed or made read-only is not replaced unasked.
        let gone = !defaults.contains(&chosen);
        if gone {
            defaults.insert(0, chosen.clone());
            called.insert(0, t("calendar.chooseCalendar").to_string());
        }
        if gone || w.writes_elsewhere() {
            let at = defaults.iter().position(|id| *id == chosen).unwrap_or(0);
            let w = Rc::downgrade(w);
            group.add(&ask::combo(
                t("settings.calendar.defaultCalendar"),
                t(if gone {
                    "settings.calendar.defaultCalendarGone"
                } else {
                    "settings.calendar.defaultCalendarHint"
                }),
                &called,
                at,
                move |picked| {
                    let (w, value) = (w.upgrade(), json!(defaults[picked]));
                    async move {
                        match w {
                            Some(w) => w.change_pref(crate::prefs::DEFAULT_CALENDAR, value).await,
                            None => false,
                        }
                    }
                },
            ));
        }
        // Only with a synced calendar for new events to go in instead.
        if w.writes_elsewhere() {
            group.add(&w.pref_switch(
                t("settings.calendar.local"),
                t("settings.calendar.localHint"),
                crate::prefs::LOCAL_CALENDAR,
                w.prefs.local_calendar(),
            ));
        }
        let add = adw::SwitchRow::builder()
            .title(t("settings.calendar.autoAddInvites"))
            .subtitle(t("settings.calendar.autoAddInvitesHint"))
            .active(prefs["auto_add_invites"] == true)
            .build();
        let weak = Rc::downgrade(w);
        add.connect_active_notify(move |row| {
            let (w, value) = (weak.upgrade(), json!(row.is_active()));
            glib::spawn_future_local(async move {
                if let Some(w) = w {
                    w.set_pref("auto_add_invites", value).await;
                }
            });
        });
        group.add(&add);
        if ids.iter().any(|id| !id.is_empty()) {
            let now = str_of(prefs, "invite_calendar");
            // One since removed or made read-only is this computer's, or the
            // first that takes events, as the core then files there.
            let at = ids.iter().position(|id| *id == now).unwrap_or(0);
            let w = Rc::downgrade(w);
            group.add(&ask::combo(
                t("settings.calendar.inviteCalendar"),
                "",
                &names,
                at,
                move |picked| {
                    let (w, value) = (w.upgrade(), json!(ids[picked]));
                    async move {
                        match w {
                            Some(w) => w.set_pref("invite_calendar", value).await,
                            None => false,
                        }
                    }
                },
            ));
        }
        group
    }

    fn accounts(
        self: &Rc<Self>,
        w: &Rc<Window>,
        accounts: &[Value],
        tasks: &[Value],
    ) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(t("settings.calendars.accounts"))
            .description(if accounts.is_empty() {
                t("settings.calendars.intro")
            } else {
                ""
            })
            .build();
        for account in accounts {
            group.add(&self.account(w, account, tasks));
        }
        // Google Tasks whose calendars aren't here.
        for account in tasks {
            let email = str_of(account, "email");
            let known = accounts.iter().any(|calendar| {
                calendar["google"] == true && str_of(calendar, "username") == email
            });
            if !known {
                group.add(&self.google_tasks(w, &email, Some(account)));
            }
        }
        let add = adw::ButtonRow::builder()
            .title(t("accounts.actions.addAccount"))
            .start_icon_name("list-add-symbolic")
            .build();
        let (weak, then) = (self.w.clone(), self.reload());
        add.connect_activated(move |_| {
            if let Some(w) = weak.upgrade() {
                w.add_dav(&CALENDARS, then.clone());
            }
        });
        group.add(&add);
        let google = adw::ButtonRow::builder()
            .title(tf("accounts.oauth.signInWith", &[("provider", &"Google")]))
            .build();
        let (weak, then) = (self.w.clone(), self.reload());
        google.connect_activated(move |_| {
            if let Some(w) = weak.upgrade() {
                w.add_google(&CALENDARS, None, then.clone());
            }
        });
        group.add(&google);
        if w.core.offers("caldav.subscribe") {
            let subscribe = adw::ButtonRow::builder()
                .title(t("settings.calendars.subscribe"))
                .build();
            let (weak, then) = (self.w.clone(), self.reload());
            subscribe.connect_activated(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.subscribe_calendar(then.clone());
                }
            });
            group.add(&subscribe);
        }
        group
    }

    fn account(
        self: &Rc<Self>,
        w: &Rc<Window>,
        account: &Value,
        tasks: &[Value],
    ) -> adw::ExpanderRow {
        let (id, google) = (str_of(account, "id"), account["google"] == true);
        // A calendar subscribed to by its address: no login, and read-only.
        let subscription = account["subscription"] == true;
        // A CalDAV server, whose calendars are made, renamed and deleted here.
        let own_server = !google && !subscription;
        let row = adw::ExpanderRow::builder()
            .title(str_of(account, "name"))
            .subtitle(dav::status(account))
            .use_markup(false)
            .expanded(self.open.borrow().contains(&id))
            .build();
        if !str_of(account, "last_error").is_empty() {
            row.add_css_class("error");
        }
        let (open, opened) = (Rc::downgrade(&self.open), id.clone());
        row.connect_expanded_notify(move |row| {
            if let Some(open) = open.upgrade() {
                if row.is_expanded() {
                    open.borrow_mut().insert(opened.clone());
                } else {
                    open.borrow_mut().remove(&opened);
                }
            }
        });
        let calendars = account["calendars"].as_array().cloned().unwrap_or_default();
        for calendar in calendars
            .iter()
            .filter(|calendar| calendar["events"] == true)
        {
            row.add_row(&self.calendar(calendar, !own_server));
        }
        for list in calendars
            .iter()
            .filter(|list| list["tasks"] == true || list["tasks_enabled"] == true)
        {
            row.add_row(&self.switch(
                &format!("{}: {}", t("tasks.title"), str_of(list, "name")),
                list["tasks_enabled"] == true,
                "caldav.setTasksEnabled",
                &str_of(list, "id"),
            ));
        }
        if google {
            let email = str_of(account, "username");
            let connected = tasks.iter().find(|known| str_of(known, "email") == email);
            row.add_row(&self.google_tasks(w, &email, connected));
        }
        let button = |title: &str, run: Box<dyn Fn(Rc<Page>, Rc<Window>)>| {
            let button = adw::ButtonRow::builder().title(title).build();
            let this = Rc::downgrade(self);
            button.connect_activated(move |_| {
                if let Some(this) = this.upgrade()
                    && let Some(w) = this.w.upgrade()
                {
                    run(this, w);
                }
            });
            button
        };
        if own_server {
            let account_id = id.clone();
            row.add_row(&button(
                t("settings.calendars.newCalendar"),
                Box::new(move |this, w| this.edit_calendar(&w, Err(&account_id))),
            ));
        }
        let name = adw::EntryRow::builder()
            .title(t("settings.calendars.accountName"))
            .text(str_of(account, "name"))
            .show_apply_button(true)
            .build();
        let (this, account_id) = (Rc::downgrade(self), id.clone());
        let before = name.text();
        name.connect_changed(move |row| {
            let Some(this) = this.upgrade() else { return };
            if row.text() != before {
                this.naming.borrow_mut().insert(account_id.clone());
                return;
            }
            this.naming.borrow_mut().remove(&account_id);
            if this.behind.get() {
                this.load_unless_naming();
            }
        });
        let (this, account_id) = (Rc::downgrade(self), id.clone());
        name.connect_apply(move |row| {
            if let Some(this) = this.upgrade() {
                let params = json!({ "account_id": account_id, "display_name": row.text().trim() });
                this.change("caldav.renameAccount", params);
            }
        });
        row.add_row(&name);
        row.add_row(&w.interval_row(account));
        let (account_id, email) = (id.clone(), str_of(account, "username"));
        let tasks_too = tasks.iter().any(|known| str_of(known, "email") == email);
        row.add_row(&button(
            t("settings.calendars.syncNow"),
            Box::new(move |this, w| {
                let (id, email) = (account_id.clone(), email.clone());
                let then = this.reload();
                glib::spawn_future_local(async move {
                    w.change_dav("caldav.sync", json!({ "account_id": id }))
                        .await;
                    if google && tasks_too {
                        w.change_dav("googleTasks.sync", json!({ "email": email }))
                            .await;
                    }
                    then();
                });
            }),
        ));
        let (account_id, email) = (id.clone(), str_of(account, "username"));
        let sign_in = button(
            if google {
                t("chats.signInAgain")
            } else {
                t("settings.calendars.updatePassword")
            },
            Box::new(move |this, w| {
                let id = account_id.clone();
                if google {
                    w.add_google(&CALENDARS, Some((id, email.clone())), this.reload());
                    return;
                }
                glib::spawn_future_local(async move {
                    let password = ask::secret(
                        &w.front(),
                        t("settings.calendars.updatePassword"),
                        "",
                        t("accounts.fields.password"),
                        t("buttons.save"),
                        false,
                    )
                    .await;
                    if let Some(password) = password {
                        this.change(
                            "caldav.setPassword",
                            json!({ "account_id": id, "password": password }),
                        );
                    }
                });
            }),
        );
        if !subscription {
            row.add_row(&sign_in);
        }
        let connects = account.clone();
        row.add_row(&button(
            t("settings.calendars.connection"),
            Box::new(move |this, w| w.show_connection(&connects, this.reload())),
        ));
        let (account_id, called) = (id, str_of(account, "name"));
        let (going, sure) = if subscription {
            (
                "settings.calendars.unsubscribe",
                "settings.calendars.unsubscribeConfirm",
            )
        } else {
            (
                "sync.removeDevice.action",
                "settings.calendars.removeConfirm",
            )
        };
        let remove = button(
            if subscription {
                t("settings.calendars.unsubscribe")
            } else {
                t("settings.account.removeAccount")
            },
            Box::new(move |this, w| {
                let (id, called) = (account_id.clone(), called.clone());
                glib::spawn_future_local(async move {
                    let sure = ask::confirm(
                        &w.front(),
                        t(going),
                        &tf(sure, &[("name", &called)]),
                        t(going),
                        true,
                    )
                    .await;
                    if sure
                        && w.call_unless_unsent("caldav.remove", json!({ "account_id": id }))
                            .await
                    {
                        this.reload()();
                    }
                });
            }),
        );
        remove.add_css_class("destructive-action");
        row.add_row(&remove);
        row
    }

    /// Call `method`, then show the page as it now is.
    fn change(self: &Rc<Self>, method: &'static str, params: Value) {
        let (w, then) = (self.w.upgrade(), self.reload());
        glib::spawn_future_local(async move {
            if let Some(w) = w {
                w.change_dav(method, params).await;
                then();
            }
        });
    }

    /// A switch for whether a calendar's events, or its tasks, sync here.
    fn switch(
        self: &Rc<Self>,
        title: &str,
        on: bool,
        method: &'static str,
        id: &str,
    ) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder()
            .title(title)
            .use_markup(false)
            .active(on)
            .build();
        let (this, id) = (Rc::downgrade(self), id.to_string());
        row.connect_active_notify(move |row| {
            let params = json!({ "calendar_id": id, "enabled": row.is_active() });
            let Some(this) = this.upgrade() else { return };
            glib::spawn_future_local(async move {
                if let Some(w) = this.w.upgrade() {
                    // Kept on when changes made here would be lost: the page
                    // made anew shows it so.
                    w.call_unless_unsent(method, params).await;
                    this.reload()();
                }
            });
        });
        row
    }

    /// A calendar's row; one with a name of its own (`named`), Google's or a
    /// publisher's, is not renamed or deleted here.
    fn calendar(self: &Rc<Self>, calendar: &Value, named: bool) -> adw::SwitchRow {
        let row = self.switch(
            &str_of(calendar, "name"),
            calendar["enabled"] == true,
            "caldav.setCalendarEnabled",
            &str_of(calendar, "id"),
        );
        if calendar["read_only"] == true {
            row.set_subtitle(t("calendar.readOnly"));
        }
        if let Some(dot) = super::calendars::dot(&str_of(calendar, "color")) {
            row.add_prefix(&dot);
        }
        let edit = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text(t("settings.calendars.edit"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (this, calendar) = (Rc::downgrade(self), calendar.clone());
        edit.connect_clicked(move |_| {
            if let Some(this) = this.upgrade()
                && let Some(w) = this.w.upgrade()
            {
                this.edit_calendar(&w, Ok((&calendar, named)));
            }
        });
        row.add_suffix(&edit);
        row
    }

    /// Change a calendar (if `named` only its colour), or make one in the
    /// account whose id is given instead.
    fn edit_calendar(self: &Rc<Self>, w: &Rc<Window>, of: Result<(&Value, bool), &str>) {
        let known = of.ok().map(|(calendar, _)| calendar.clone());
        let named = of.is_ok_and(|(_, named)| named);
        let old = known.clone().unwrap_or_default();
        let name = adw::EntryRow::builder()
            .title(t("settings.calendars.accountName"))
            .text(str_of(&old, "name"))
            .sensitive(!named)
            .build();
        let start = gdk::RGBA::parse(str_of(&old, "color"))
            .or_else(|_| gdk::RGBA::parse("#3584e4"))
            .expect("a colour");
        let color = gtk::ColorDialogButton::builder()
            .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
            .rgba(&start)
            .valign(gtk::Align::Center)
            .build();
        let color_row = adw::ActionRow::builder()
            .title(t("settings.account.color"))
            .build();
        color_row.add_suffix(&color);
        let group = adw::PreferencesGroup::new();
        group.add(&name);
        group.add(&color_row);
        let more = adw::PreferencesGroup::new();
        let mut groups = vec![&group];
        let delete = adw::ButtonRow::builder()
            .title(t("settings.calendars.deleteCalendar"))
            .build();
        delete.add_css_class("destructive-action");
        if known.is_some() && !named && old["read_only"] != true {
            more.add(&delete);
            groups.push(&more);
        }
        let (window, then) = (w.clone(), self.reload());
        let account = of.err().unwrap_or_default().to_string();
        let before = old.clone();
        let is_new = known.is_none();
        let first = name.clone();
        let (dialog, _) = feeds::form(
            if is_new {
                t("settings.calendars.newCalendar")
            } else {
                t("settings.calendars.edit")
            },
            if is_new {
                t("settings.calendars.create")
            } else {
                t("buttons.save")
            },
            &groups,
            move || {
                let (called, picked) = (name.text().trim().to_string(), hex(&color.rgba()));
                let (w, then) = (window.clone(), then.clone());
                let (method, params) = if is_new {
                    (
                        "caldav.createCalendar",
                        json!({ "account_id": account, "name": called, "color": picked }),
                    )
                } else {
                    // Only what changed: a server may refuse the rest.
                    let mut params = json!({ "calendar_id": before["id"] });
                    if called != str_of(&before, "name") {
                        params["name"] = json!(called);
                    }
                    if picked != hex(&start) {
                        params["color"] = json!(picked);
                    }
                    ("caldav.updateCalendar", params)
                };
                async move {
                    if called.is_empty() {
                        return Err(fill_in("views.name"));
                    }
                    if is_new || params.as_object().is_some_and(|params| params.len() > 1) {
                        w.core.call(method, params).await?;
                    }
                    then();
                    Ok(())
                }
            },
        );
        let (this, weak, closing) = (Rc::downgrade(self), self.w.clone(), dialog.downgrade());
        delete.connect_activated(move |_| {
            let (this, w, closing) = (this.clone(), weak.upgrade(), closing.clone());
            let (id, called) = (old["id"].clone(), str_of(&old, "name"));
            glib::spawn_future_local(async move {
                let Some(w) = w else { return };
                let sure = ask::confirm(
                    &w.front(),
                    t("buttons.delete"),
                    &tf(
                        "settings.calendars.deleteCalendarConfirm",
                        &[("name", &called)],
                    ),
                    t("buttons.delete"),
                    true,
                )
                .await;
                if !sure {
                    return;
                }
                if let Some(dialog) = closing.upgrade() {
                    dialog.force_close();
                }
                if let Some(this) = this.upgrade() {
                    this.change("caldav.deleteCalendar", json!({ "calendar_id": id }));
                }
            });
        });
        dialog.present(Some(&w.front()));
        if is_new {
            first.grab_focus();
        }
    }

    /// Whether a Google account's tasks sync here.
    fn google_tasks(
        self: &Rc<Self>,
        w: &Rc<Window>,
        email: &str,
        connected: Option<&Value>,
    ) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder()
            .title("Google Tasks")
            .use_markup(false)
            .active(connected.is_some())
            .build();
        if let Some(account) = connected {
            row.set_subtitle(&format!("{email} · {}", dav::status(account)));
        }
        let (this, w, email) = (Rc::downgrade(self), Rc::downgrade(w), email.to_string());
        row.connect_active_notify(move |row| {
            let (Some(this), Some(w)) = (this.upgrade(), w.upgrade()) else {
                return;
            };
            let (on, email) = (row.is_active(), email.clone());
            glib::spawn_future_local(async move {
                if on {
                    let added = w
                        .connect_google("google_tasks", "googleTasks.add", &email, "")
                        .await;
                    if let Err(err) = added {
                        w.say_in_front(&because(t("settings.calendars.addFailed"), &err));
                    }
                } else {
                    let sure = ask::confirm(
                        &w.front(),
                        t("sync.removeDevice.action"),
                        &tf("settings.tasks.removeGoogleConfirm", &[("email", &email)]),
                        t("sync.removeDevice.action"),
                        true,
                    )
                    .await;
                    if sure {
                        w.call_unless_unsent("googleTasks.remove", json!({ "email": email }))
                            .await;
                    }
                }
                this.reload()();
            });
        });
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_goes_there_and_back() {
        for color in ["#1a5fb4", "#ffffff", "#000000"] {
            assert_eq!(hex(&gdk::RGBA::parse(color).unwrap()), color);
        }
    }
}
