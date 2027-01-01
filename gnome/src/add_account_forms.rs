//! The forms of the Add Account dialog: signing in in the browser, naming a
//! mail server, and following feeds.

use super::Window;
use super::accounts::{MailSecurity, PROVIDERS, Provider};
use super::i18n::{t, tf};
use super::online_accounts::{Account, MailServer};
use adw::prelude::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The services that sign in in the browser.
pub(super) struct BrowserForm {
    pub(super) page: gtk::ScrolledWindow,
    /// What the page scrolls.
    pub(super) panel: gtk::Box,
    pub(super) buttons: Vec<(&'static Provider, gtk::Button)>,
    waiting: gtk::Label,
    error_box: gtk::Box,
    error_label: gtk::Label,
    /// Whether the core can sign in this way.
    offered: bool,
}

impl BrowserForm {
    pub(super) fn new(offered: bool) -> Rc<BrowserForm> {
        let oauth_panel = gtk::Box::new(gtk::Orientation::Vertical, 16);
        oauth_panel.add_css_class("add-account-pane");

        let oauth_buttons_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let oauth_buttons: Vec<(&'static Provider, gtk::Button)> = PROVIDERS
            .iter()
            .map(|provider| {
                let inner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                inner.set_halign(gtk::Align::Center);
                let icon = gtk::Image::from_resource(provider.icon_resource);
                icon.set_pixel_size(18);
                let text = gtk::Label::new(Some(&tf(
                    "accounts.oauth.signInWith",
                    &[("provider", &provider.button_name)],
                )));
                inner.append(&icon);
                inner.append(&text);
                let btn = gtk::Button::builder()
                    .child(&inner)
                    .sensitive(offered)
                    .css_classes(["add-account-oauth-button"])
                    .build();
                oauth_buttons_box.append(&btn);
                (provider, btn)
            })
            .collect();
        oauth_panel.append(&oauth_buttons_box);

        let oauth_waiting = gtk::Label::builder()
            .halign(gtk::Align::Center)
            .wrap(true)
            .visible(false)
            .css_classes(["caption", "accent"])
            .build();
        oauth_panel.append(&oauth_waiting);

        if !offered {
            let note = gtk::Label::builder()
                .label(t("gnome.account.browserSignInHint"))
                .halign(gtk::Align::Start)
                .wrap(true)
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build();
            oauth_panel.append(&note);
        }

        let (oauth_error_box, oauth_error_label) = error_box();
        oauth_panel.append(&oauth_error_box);

        let oauth_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&oauth_panel)
            .build();
        Rc::new(BrowserForm {
            page: oauth_scroll,
            panel: oauth_panel,
            buttons: oauth_buttons,
            waiting: oauth_waiting,
            error_box: oauth_error_box,
            error_label: oauth_error_label,
            offered,
        })
    }

    /// The browser is open on `provider`'s page.
    pub(super) fn wait_for(&self, provider: &Provider) {
        self.error_box.set_visible(false);
        self.waiting.set_label(&tf(
            "accounts.oauth.waitingForSignIn",
            &[("provider", &provider.name)],
        ));
        self.waiting.set_visible(true);
        for (_, btn) in &self.buttons {
            btn.set_sensitive(false);
        }
    }

    /// Signed in there: the account is being added.
    pub(super) fn finishing(&self) {
        self.waiting.set_label(t("accounts.oauth.finishingSignIn"));
    }

    /// Ready for another try.
    pub(super) fn ready_again(&self) {
        self.waiting.set_visible(false);
        for (_, btn) in &self.buttons {
            btn.set_sensitive(self.offered);
        }
    }

    pub(super) fn show_error(&self, message: &str) {
        self.error_label.set_label(message);
        self.error_box.set_visible(true);
    }
}

/// A mail account by its address and password, its servers looked up.
pub(super) struct MailForm {
    pub(super) page: gtk::Box,
    /// What the page scrolls.
    pub(super) panel: gtk::Box,
    pub(super) email: adw::EntryRow,
    pub(super) password: adw::PasswordEntryRow,
    password_group: adw::PreferencesGroup,
    sender_name: adw::EntryRow,
    display_name: adw::EntryRow,
    pub(super) username: adw::EntryRow,
    username_touched: Rc<Cell<bool>>,
    username_syncing: Rc<Cell<bool>>,
    imap: Rc<CustomServer>,
    smtp: Rc<CustomServer>,
    /// The desktop's account it was filled in from.
    online: RefCell<Option<Account>>,
    adv_revealer: gtk::Revealer,
    adv_chevron: gtk::Image,
    discover_row: gtk::Box,
    discover_spinner: adw::Spinner,
    discover_label: gtk::Label,
    app_pw_box: gtk::Box,
    app_pw_text: gtk::Label,
    app_pw_link: gtk::LinkButton,
    sign_in_hint_box: gtk::Box,
    sign_in_hint_text: gtk::Label,
    pub(super) sign_in_hint_btn: gtk::Button,
    /// Whom the hint would sign in with instead.
    sign_in_hint_provider: Cell<Option<&'static Provider>>,
    /// Counts the lookups: one overtaken by a later one is dropped.
    discovery_gen: Cell<u64>,
    /// The address whose servers were found.
    found_for: RefCell<String>,
    error_box: gtk::Box,
    error_label: gtk::Label,
    /// Whether the servers can be chosen, or are a Meron server's own.
    names_servers: bool,
    offers_oauth: bool,
}

impl MailForm {
    pub(super) fn new(
        notice: Option<gtk::Label>,
        names_servers: bool,
        offers_oauth: bool,
    ) -> Rc<MailForm> {
        let custom_panel = gtk::Box::new(gtk::Orientation::Vertical, 14);
        custom_panel.add_css_class("add-account-pane");

        let email = adw::EntryRow::builder()
            .title(t("accounts.fields.emailAddress"))
            .input_purpose(gtk::InputPurpose::Email)
            .build();
        let password = adw::PasswordEntryRow::builder()
            .title(t("accounts.fields.password"))
            .build();
        let sender_name = adw::EntryRow::builder()
            .title(t("accounts.fields.senderNameOutgoing"))
            .build();

        let email_group = adw::PreferencesGroup::new();
        email_group.add(&email);
        custom_panel.append(&email_group);

        // Live autodiscovery status line right below Email Address.
        let discover_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        discover_row.set_visible(false);
        discover_row.set_margin_start(4);
        let discover_spinner = adw::Spinner::new();
        discover_spinner.set_size_request(14, 14);
        discover_spinner.set_visible(false);
        let discover_label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption"])
            .build();
        discover_row.append(&discover_spinner);
        discover_row.append(&discover_label);
        custom_panel.append(&discover_row);

        let pass_group = adw::PreferencesGroup::new();
        pass_group.add(&password);
        custom_panel.append(&pass_group);
        if let Some(notice) = notice {
            custom_panel.append(&notice);
        }

        // "Sign in with Google / Outlook instead" info card.
        let sign_in_hint_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        sign_in_hint_box.add_css_class("add-account-hint");
        sign_in_hint_box.set_visible(false);
        let sign_in_hint_icon = gtk::Image::from_icon_name("dialog-information-symbolic");
        sign_in_hint_icon.set_valign(gtk::Align::Start);
        sign_in_hint_icon.set_margin_top(2);
        sign_in_hint_icon.add_css_class("accent");
        let sign_in_hint_col = gtk::Box::new(gtk::Orientation::Vertical, 6);
        sign_in_hint_col.set_hexpand(true);
        let sign_in_hint_text = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption"])
            .build();
        let sign_in_hint_btn = gtk::Button::builder()
            .halign(gtk::Align::Start)
            .css_classes(["flat", "accent", "add-account-inline-link"])
            .build();
        sign_in_hint_col.append(&sign_in_hint_text);
        sign_in_hint_col.append(&sign_in_hint_btn);
        sign_in_hint_box.append(&sign_in_hint_icon);
        sign_in_hint_box.append(&sign_in_hint_col);
        custom_panel.append(&sign_in_hint_box);

        // App-password info card.
        let app_pw_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        app_pw_box.add_css_class("add-account-hint");
        app_pw_box.set_visible(false);
        let app_pw_icon = gtk::Image::from_icon_name("dialog-information-symbolic");
        app_pw_icon.set_valign(gtk::Align::Start);
        app_pw_icon.set_margin_top(2);
        app_pw_icon.add_css_class("accent");
        let app_pw_col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        app_pw_col.set_hexpand(true);
        let app_pw_text = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption"])
            .build();
        let app_pw_link = gtk::LinkButton::builder()
            .label(t("accounts.createAppPassword"))
            .halign(gtk::Align::Start)
            .visible(false)
            .css_classes(["add-account-inline-link"])
            .build();
        app_pw_col.append(&app_pw_text);
        app_pw_col.append(&app_pw_link);
        app_pw_box.append(&app_pw_icon);
        app_pw_box.append(&app_pw_col);
        custom_panel.append(&app_pw_box);

        let sender_group = adw::PreferencesGroup::new();
        sender_group.add(&sender_name);
        custom_panel.append(&sender_group);

        // Collapsible Advanced Server Settings.
        let (adv_toggle, adv_chevron) = disclosure_toggle(t("accounts.advancedServerSettings"));
        let adv_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .reveal_child(false)
            .build();
        let adv_body = gtk::Box::new(gtk::Orientation::Vertical, 12);

        let display_name = adw::EntryRow::builder()
            .title(t("accounts.fields.displayNameMeronOnly"))
            .build();
        let display_group = adw::PreferencesGroup::new();
        display_group.add(&display_name);
        adv_body.append(&display_group);

        let imap = CustomServer::new(
            t("accounts.fields.imapHost"),
            993,
            t("accounts.fields.imapSecurity"),
        );
        let smtp = CustomServer::new(
            t("accounts.fields.smtpHost"),
            465,
            t("accounts.fields.smtpSecurity"),
        );
        let username = adw::EntryRow::builder()
            .title(t("accounts.fields.username"))
            .build();
        let username_touched = Rc::new(Cell::new(false));
        let username_syncing = Rc::new(Cell::new(false));
        {
            let (touched, syncing) = (username_touched.clone(), username_syncing.clone());
            username.connect_changed(move |entry| {
                if !syncing.get() {
                    touched.set(!entry.text().trim().is_empty());
                }
            });
        }

        if names_servers {
            let imap_group = adw::PreferencesGroup::new();
            imap_group.add(&imap.host);
            imap_group.add(&imap.port);
            imap_group.add(&imap.security);
            adv_body.append(&imap_group);

            let smtp_group = adw::PreferencesGroup::new();
            smtp_group.add(&smtp.host);
            smtp_group.add(&smtp.port);
            smtp_group.add(&smtp.security);
            adv_body.append(&smtp_group);

            let user_group = adw::PreferencesGroup::new();
            user_group.add(&username);
            adv_body.append(&user_group);
        }

        adv_revealer.set_child(Some(&adv_body));
        custom_panel.append(&adv_toggle);
        custom_panel.append(&adv_revealer);

        {
            let (revealer, chevron) = (adv_revealer.clone(), adv_chevron.clone());
            adv_toggle.connect_clicked(move |_| {
                disclose(&revealer, &chevron, !revealer.reveals_child());
            });
        }

        let (custom_error_box, custom_error_label) = error_box();

        let custom_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&custom_panel)
            .build();
        // Below what scrolls, so it is seen where Save is pressed.
        custom_scroll.set_vexpand(true);
        custom_error_box.set_margin_start(18);
        custom_error_box.set_margin_end(18);
        custom_error_box.set_margin_top(6);
        custom_error_box.set_margin_bottom(6);
        let custom_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        custom_page.append(&custom_scroll);
        custom_page.append(&custom_error_box);
        let form = Rc::new(MailForm {
            page: custom_page,
            panel: custom_panel,
            email,
            password,
            password_group: pass_group,
            sender_name,
            display_name,
            username,
            username_touched,
            username_syncing,
            imap,
            smtp,
            online: RefCell::default(),
            adv_revealer,
            adv_chevron,
            discover_row,
            discover_spinner,
            discover_label,
            app_pw_box,
            app_pw_text,
            app_pw_link,
            sign_in_hint_box,
            sign_in_hint_text,
            sign_in_hint_btn,
            sign_in_hint_provider: Cell::new(None),
            discovery_gen: Cell::new(0),
            found_for: RefCell::default(),
            error_box: custom_error_box,
            error_label: custom_error_label,
            names_servers,
            offers_oauth,
        });
        let weak = Rc::downgrade(&form);
        form.email.connect_changed(move |_| {
            if let Some(form) = weak.upgrade() {
                form.leave_online();
            }
        });
        let weak = Rc::downgrade(&form);
        let named: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(form) = weak.upgrade() {
                form.name_password();
            }
        });
        for entry in [&form.username, &form.imap.host, &form.smtp.host] {
            let named = named.clone();
            entry.connect_changed(move |_| named());
        }
        for server in [&form.imap, &form.smtp] {
            let on_port = named.clone();
            server.port.connect_value_notify(move |_| on_port());
            let on_security = named.clone();
            server
                .security
                .connect_selected_notify(move |_| on_security());
        }
        form
    }

    /// Fill it in from one of the desktop's accounts, to check and save.
    pub(super) fn fill_from(&self, account: Account) {
        let Some(mail) = account.mail.clone() else {
            return;
        };
        self.online.take();
        // A lookup for an address typed before must not answer into this.
        self.discovery_gen
            .set(self.discovery_gen.get().wrapping_add(1));
        for hint in [
            &self.discover_row,
            &self.app_pw_box,
            &self.sign_in_hint_box,
            &self.error_box,
        ] {
            hint.set_visible(false);
        }
        self.email.set_text(&mail.email);
        *self.found_for.borrow_mut() = self.address();
        self.sender_name.set_text(&mail.sender_name);
        self.display_name.set_text("");
        self.imap.fill(&mail.imap);
        match &mail.smtp {
            Some(smtp) => self.smtp.fill(smtp),
            None => self.smtp.reset(),
        }
        self.username.set_text(&mail.username);
        self.password.set_text("");
        // One that only receives lacks a server.
        self.set_advanced_open(mail.smtp.is_none());
        self.online.replace(Some(account));
        self.name_password();
    }

    /// Another address is another mailbox: its password must not go to the
    /// servers filled in for the desktop's account.
    fn leave_online(&self) {
        let mail = self.online.borrow().as_ref().and_then(|of| of.mail.clone());
        let Some(mail) = mail.filter(|mail| mail.email != self.address()) else {
            return;
        };
        self.online.take();
        if self.sender_name.text() == mail.sender_name {
            self.sender_name.set_text("");
        }
        self.imap.reset();
        self.smtp.reset();
        self.username.set_text("");
        self.password.set_text("");
        self.found_for.borrow_mut().clear();
        self.name_password();
    }

    /// The desktop's account it was filled in from, while it still has its
    /// servers and login. Its password then stands for a blank one.
    fn as_online(&self) -> Option<Account> {
        let online = self.online.borrow();
        let mail = online.as_ref()?.mail.as_ref()?;
        let same = mail.has_one_login()
            && self.address() == mail.email
            && self.username.text().trim() == mail.username
            && self.imap.is(&mail.imap)
            && mail.smtp.as_ref().is_some_and(|smtp| self.smtp.is(smtp));
        same.then(|| online.clone()).flatten()
    }

    /// Whose password to ask the desktop for, as none is typed.
    pub(super) fn password_from(&self) -> Option<Account> {
        self.as_online().filter(|_| self.password.text().is_empty())
    }

    fn name_password(&self) {
        let online = self.as_online().is_some();
        self.password.set_title(t(if online {
            "accounts.online.password"
        } else {
            "accounts.fields.password"
        }));
        self.password_group
            .set_description(online.then(|| t("accounts.online.passwordHint")));
    }

    pub(super) fn address(&self) -> String {
        self.email.text().trim().to_string()
    }

    /// Whether enough is filled in to be saved.
    pub(super) fn is_ready(&self) -> bool {
        self.email.text().contains('@')
            && (!self.password.text().is_empty() || self.password_from().is_some())
    }

    pub(super) fn set_advanced_open(&self, open: bool) {
        disclose(&self.adv_revealer, &self.adv_chevron, open);
    }

    pub(super) fn hinted_provider(&self) -> Option<&'static Provider> {
        self.sign_in_hint_provider.get()
    }

    pub(super) fn show_error(&self, message: &str) {
        self.error_label.set_label(message);
        self.error_box.set_visible(true);
    }

    pub(super) fn hide_error(&self) {
        self.error_box.set_visible(false);
    }

    /// What the core connects the account `id` with.
    pub(super) fn connect_params(&self, id: &str, address: &str, password: &str) -> Value {
        let (host, port, tls, starttls) = self.imap.settings();
        let (smtp_host, smtp_port, smtp_tls, smtp_starttls) = self.smtp.settings();
        let user = match self.username.text().trim() {
            "" => address.to_string(),
            user => user.to_string(),
        };
        let sender = self.sender_name.text().trim().to_string();
        let shown_name = match self.display_name.text().trim() {
            "" => sender.clone(),
            name => name.to_string(),
        };
        json!({
            "id": id,
            "host": host,
            "port": port,
            "user": user,
            "password": password,
            "tls": tls,
            "starttls": starttls,
            "smtp_host": smtp_host,
            "smtp_port": smtp_port,
            "smtp_tls": smtp_tls,
            "smtp_starttls": smtp_starttls,
            "email": address,
            "display_name": shown_name,
            "sender_name": sender,
            "provider": "custom",
        })
    }

    /// Look up the servers of the address typed, unless that was done.
    pub(super) fn discover(self: &Rc<Self>, w: &Rc<Window>) -> impl Future<Output = ()> + use<> {
        let address = self.address();
        let (w, form) = (w.clone(), self.clone());
        async move {
            if !form.names_servers
                || (!address.is_empty() && form.found_for.borrow().eq_ignore_ascii_case(&address))
            {
                return;
            }
            // What was found, or is still looked up, was for another
            // address.
            let generation = form.discovery_gen.get().wrapping_add(1);
            form.discovery_gen.set(generation);
            form.found_for.borrow_mut().clear();
            form.imap.forget_discovery();
            form.smtp.forget_discovery();
            if !form.username_touched.get() {
                form.username_syncing.set(true);
                form.username.set_text("");
                form.username_syncing.set(false);
            }

            form.app_pw_box.set_visible(false);
            form.sign_in_hint_box.set_visible(false);
            form.sign_in_hint_provider.replace(None);
            if !address.contains('@') || address.ends_with('@') {
                form.discover_row.set_visible(false);
                return;
            }
            form.discover_row.set_visible(true);
            form.discover_spinner.set_visible(true);
            form.discover_label.remove_css_class("accent");
            form.discover_label.remove_css_class("warning");
            form.discover_label.add_css_class("dim-label");
            form.discover_label
                .set_label(t("accounts.discovery.lookingUp"));

            let found = w
                .core
                .call("account.autodiscover", json!({ "email": address }))
                .await;
            if form.discovery_gen.get() != generation
                || !form.email.text().trim().eq_ignore_ascii_case(&address)
            {
                return;
            }
            form.discover_spinner.set_visible(false);
            let Ok(found) = found else {
                form.discover_row.set_visible(false);
                return;
            };

            form.imap.apply_discovery(
                &found["imap_host"],
                &found["imap_port"],
                &found["imap_security"],
            );
            form.smtp.apply_discovery(
                &found["smtp_host"],
                &found["smtp_port"],
                &found["smtp_security"],
            );
            if !form.username_touched.get() {
                form.username_syncing.set(true);
                form.username
                    .set_text(found["username"].as_str().unwrap_or(&address));
                form.username_syncing.set(false);
            }

            // Sign-in instead hint (Google / Outlook).
            if form.offers_oauth
                && let Some(sign_in) = found["sign_in"].as_str()
                && let Some(provider) = PROVIDERS.iter().find(|p| p.id == sign_in)
            {
                form.sign_in_hint_provider.replace(Some(provider));
                form.sign_in_hint_text.set_label(&tf(
                    "accounts.discovery.signInInstead",
                    &[("provider", &provider.button_name)],
                ));
                form.sign_in_hint_btn.set_label(&tf(
                    "accounts.oauth.signInWith",
                    &[("provider", &provider.button_name)],
                ));
                form.sign_in_hint_box.set_visible(true);
            }

            // App-password hint.
            let app_password = &found["app_password_hint"];
            if let Some(provider) = app_password["provider"].as_str() {
                form.app_pw_text
                    .set_label(&tf("accounts.appPasswordHint", &[("provider", &provider)]));
                let url = app_password["url"].as_str().unwrap_or_default();
                if !url.is_empty() {
                    form.app_pw_link.set_uri(url);
                    form.app_pw_link.set_visible(true);
                } else {
                    form.app_pw_link.set_visible(false);
                }
                form.app_pw_box.set_visible(true);
            }

            form.discover_label.remove_css_class("dim-label");
            if found["source"].as_str() == Some("guess") {
                form.set_advanced_open(true);
                form.discover_label.add_css_class("warning");
                form.discover_label
                    .set_label(t("mobile.status.settingsGuessed"));
            } else {
                form.discover_label.add_css_class("accent");
                let provider_name = found["provider_name"].as_str().unwrap_or_default();
                if provider_name.is_empty() {
                    form.discover_label.set_label(t("mobile.ios.settingsFound"));
                } else {
                    form.discover_label.set_label(&tf(
                        "mobile.ios.settingsFoundForProvider",
                        &[("provider", &provider_name)],
                    ));
                }
            }
            *form.found_for.borrow_mut() = address;
        }
    }
}

/// An account of feeds, with its first one.
pub(super) struct FeedForm {
    pub(super) page: gtk::ScrolledWindow,
    pub(super) name: adw::EntryRow,
    pub(super) url: adw::EntryRow,
    allowlist: adw::EntryRow,
    blocklist: adw::EntryRow,
    offline: adw::SwitchRow,
    retention: adw::ComboRow,
    error_box: gtk::Box,
    error_label: gtk::Label,
}

impl FeedForm {
    pub(super) fn new(name: &str) -> Rc<FeedForm> {
        let rss_panel = gtk::Box::new(gtk::Orientation::Vertical, 14);
        rss_panel.add_css_class("add-account-pane");

        let rss_name = adw::EntryRow::builder()
            .title(t("accounts.fields.accountName"))
            .text(name)
            .build();
        let rss_url = adw::EntryRow::builder()
            .title(t("accounts.fields.firstFeedUrl"))
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let rss_group = adw::PreferencesGroup::builder()
            .description(t("accounts.setup.feedAccountHint"))
            .build();
        rss_group.add(&rss_name);
        rss_group.add(&rss_url);
        rss_panel.append(&rss_group);

        // Collapsible Feed Settings (shown only when a First Feed URL is typed).
        let feed_settings_wrap = gtk::Box::new(gtk::Orientation::Vertical, 10);
        feed_settings_wrap.set_visible(false);
        let (feed_toggle, feed_chevron) = disclosure_toggle(t("feeds.settings.title"));
        let feed_revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .reveal_child(false)
            .build();
        let feed_body = gtk::Box::new(gtk::Orientation::Vertical, 12);

        let feed_allowlist = adw::EntryRow::builder()
            .title(t("feeds.settings.allowlist"))
            .build();
        let feed_blocklist = adw::EntryRow::builder()
            .title(t("feeds.settings.blocklist"))
            .build();
        let feed_filter_group = adw::PreferencesGroup::builder()
            .description(t("feeds.settings.filterHint"))
            .build();
        feed_filter_group.add(&feed_allowlist);
        feed_filter_group.add(&feed_blocklist);
        feed_body.append(&feed_filter_group);

        let feed_offline = adw::SwitchRow::builder()
            .title(t("feeds.settings.offline"))
            .build();
        let mut retention_labels = vec![t("feeds.settings.all").to_string()];
        retention_labels.extend(FEED_LIMITS.iter().map(|&n| feed_limit_label(n)));
        let retention_refs: Vec<&str> = retention_labels.iter().map(String::as_str).collect();
        let feed_retention = adw::ComboRow::builder()
            .title(t("feeds.settings.retention"))
            .subtitle(t("feeds.settings.retentionHint"))
            .model(&gtk::StringList::new(&retention_refs))
            .selected(0)
            .build();
        let feed_articles_group = adw::PreferencesGroup::builder()
            .title(t("feeds.settings.articles"))
            .build();
        feed_articles_group.add(&feed_offline);
        feed_articles_group.add(&feed_retention);
        feed_body.append(&feed_articles_group);

        feed_revealer.set_child(Some(&feed_body));
        feed_settings_wrap.append(&feed_toggle);
        feed_settings_wrap.append(&feed_revealer);
        rss_panel.append(&feed_settings_wrap);

        {
            let (revealer, chevron) = (feed_revealer.clone(), feed_chevron);
            feed_toggle.connect_clicked(move |_| {
                disclose(&revealer, &chevron, !revealer.reveals_child());
            });
        }
        // Only a feed has settings.
        {
            let wrap = feed_settings_wrap.clone();
            rss_url.connect_changed(move |entry| {
                wrap.set_visible(!entry.text().trim().is_empty());
            });
        }

        let (rss_error_box, rss_error_label) = error_box();
        rss_panel.append(&rss_error_box);

        let rss_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rss_panel)
            .build();
        Rc::new(FeedForm {
            page: rss_scroll,
            name: rss_name,
            url: rss_url,
            allowlist: feed_allowlist,
            blocklist: feed_blocklist,
            offline: feed_offline,
            retention: feed_retention,
            error_box: rss_error_box,
            error_label: rss_error_label,
        })
    }

    /// Whether it can be saved: named, and with no feed or a proper one.
    pub(super) fn is_ready(&self) -> bool {
        let url = self.url.text();
        let url_ok = url.trim().is_empty() || normalize_feed_url(&url).is_some();
        !self.name.text().trim().is_empty() && url_ok
    }

    /// The first feed's address, or nothing.
    pub(super) fn feed_url(&self) -> String {
        normalize_feed_url(&self.url.text()).unwrap_or_default()
    }

    /// Whether articles are fetched in full.
    pub(super) fn fetches_full(&self) -> bool {
        self.offline.is_active()
    }

    /// What the core adds the account with.
    pub(super) fn params(&self) -> Value {
        let feed_url = self.feed_url();
        let mut params = json!({
            "feed_url": feed_url,
            "display_name": self.name.text().trim(),
        });
        if !feed_url.is_empty() {
            let retention_limit = (self.retention.selected() as usize)
                .checked_sub(1)
                .and_then(|i| FEED_LIMITS.get(i).copied());
            params["settings"] = json!({
                "title_allowlist": self.allowlist.text().trim(),
                "title_blocklist": self.blocklist.text().trim(),
                "fetch_full_article": self.fetches_full(),
                "retention_limit": retention_limit,
            });
        }
        params
    }

    pub(super) fn show_error(&self, message: &str) {
        self.error_label.set_label(message);
        self.error_box.set_visible(true);
    }

    pub(super) fn hide_error(&self) {
        self.error_box.set_visible(false);
    }
}

/// One server in the Add Account IMAP/SMTP advanced section, tracking user
/// edits so autodiscovery never overwrites fields the user already typed and
/// port edits auto-select security until security is edited by hand.
struct CustomServer {
    host: adw::EntryRow,
    port: adw::SpinRow,
    security: adw::ComboRow,
    default_port: u16,
    host_touched: Cell<bool>,
    port_touched: Cell<bool>,
    security_touched: Cell<bool>,
    syncing: Cell<bool>,
}

impl CustomServer {
    fn new(host_title: &str, default_port: u16, security_title: &str) -> Rc<Self> {
        let host = adw::EntryRow::builder().title(host_title).build();
        let port = adw::SpinRow::builder()
            .title(t("accounts.fields.port"))
            .adjustment(&gtk::Adjustment::new(
                default_port.into(),
                1.0,
                65535.0,
                1.0,
                10.0,
                0.0,
            ))
            .build();
        let security = adw::ComboRow::builder()
            .title(security_title)
            .model(&gtk::StringList::new(&[
                "TLS",
                "STARTTLS",
                t("accounts.security.none"),
            ]))
            .selected(MailSecurity::from_port(default_port).to_index())
            .build();
        let this = Rc::new(Self {
            host,
            port,
            security,
            default_port,
            host_touched: Cell::new(false),
            port_touched: Cell::new(false),
            security_touched: Cell::new(false),
            syncing: Cell::new(false),
        });
        let weak = Rc::downgrade(&this);
        this.host.connect_changed(move |entry| {
            if let Some(this) = weak.upgrade()
                && !this.syncing.get()
            {
                this.host_touched.set(!entry.text().trim().is_empty());
            }
        });
        let weak = Rc::downgrade(&this);
        this.port.connect_value_notify(move |spin| {
            if let Some(this) = weak.upgrade()
                && !this.syncing.get()
            {
                this.port_touched.set(true);
                if !this.security_touched.get() {
                    let port = spin.value() as u16;
                    this.syncing.set(true);
                    this.security
                        .set_selected(MailSecurity::from_port(port).to_index());
                    this.syncing.set(false);
                }
            }
        });
        let weak = Rc::downgrade(&this);
        this.security.connect_selected_notify(move |_| {
            if let Some(this) = weak.upgrade()
                && !this.syncing.get()
            {
                this.security_touched.set(true);
            }
        });
        this
    }

    /// Set it as `server` is, like one typed.
    fn fill(&self, server: &MailServer) {
        self.host.set_text(&server.host);
        self.port.set_value(server.port.into());
        self.security.set_selected(server.security.to_index());
        for touched in [
            &self.host_touched,
            &self.port_touched,
            &self.security_touched,
        ] {
            touched.set(true);
        }
    }

    /// As it was before anything was typed or found.
    fn reset(&self) {
        for touched in [
            &self.host_touched,
            &self.port_touched,
            &self.security_touched,
        ] {
            touched.set(false);
        }
        self.forget_discovery();
    }

    fn is(&self, server: &MailServer) -> bool {
        self.settings().0 == server.host
            && self.port.value() as u16 == server.port
            && self.security.selected() == server.security.to_index()
    }

    /// Drop what was found for another address, whose server the next
    /// password must not go to. What was set by hand stays.
    fn forget_discovery(&self) {
        if self.host_touched.get() {
            return;
        }
        self.syncing.set(true);
        self.host.set_text("");
        if !self.port_touched.get() {
            self.port.set_value(self.default_port.into());
            if !self.security_touched.get() {
                self.security
                    .set_selected(MailSecurity::from_port(self.default_port).to_index());
            }
        }
        self.syncing.set(false);
    }

    fn apply_discovery(&self, host: &Value, port: &Value, security: &Value) {
        let host_str = host.as_str().unwrap_or_default();
        let discovered_port = port.as_u64().unwrap_or(0) as u16;
        let discovered_security = security.as_str().and_then(MailSecurity::from_str);
        self.syncing.set(true);
        if !self.host_touched.get() && !host_str.is_empty() {
            self.host.set_text(host_str);
        }
        if !self.host_touched.get() && !self.port_touched.get() && discovered_port > 0 {
            self.port.set_value(discovered_port.into());
            if !self.security_touched.get() {
                let sec =
                    discovered_security.unwrap_or_else(|| MailSecurity::from_port(discovered_port));
                self.security.set_selected(sec.to_index());
            }
        }
        self.syncing.set(false);
    }

    fn settings(&self) -> (String, u16, bool, bool) {
        let port = self.port.value() as u16;
        let (tls, starttls) = MailSecurity::from_index(self.security.selected()).flags();
        (self.host.text().trim().to_string(), port, tls, starttls)
    }
}

/// Normalize a feed URL typed without a scheme.
fn normalize_feed_url(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    Some(if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    })
}

/// Retention limits offered in the feed settings dropdown.
const FEED_LIMITS: [u64; 7] = [0, 50, 100, 200, 500, 1000, 5000];

fn feed_limit_label(limit: u64) -> String {
    match limit {
        0 => t("feeds.settings.all").to_string(),
        n => format!("{}: {n}", t("feeds.settings.retention")),
    }
}

/// Inline error callout, matching Meron's `AccountDialogError`.
fn error_box() -> (gtk::Box, gtk::Label) {
    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    box_.add_css_class("add-account-error");
    box_.set_visible(false);
    let icon = gtk::Image::from_icon_name("dialog-error-symbolic");
    icon.set_valign(gtk::Align::Start);
    icon.set_margin_top(2);
    let label = gtk::Label::builder()
        .halign(gtk::Align::Start)
        .hexpand(true)
        .wrap(true)
        .xalign(0.0)
        .selectable(true)
        .build();
    box_.append(&icon);
    box_.append(&label);
    (box_, label)
}

/// A collapsible disclosure toggle button with rotating chevron, matching
/// Meron's `Advanced server settings` / `Feed settings` disclosures.
fn disclosure_toggle(title: &str) -> (gtk::Button, gtk::Image) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let chevron = gtk::Image::from_icon_name("pan-end-symbolic");
    chevron.set_pixel_size(14);
    let label = gtk::Label::builder()
        .label(title)
        .css_classes(["caption-heading", "dim-label"])
        .build();
    row.append(&chevron);
    row.append(&label);
    let button = gtk::Button::builder()
        .child(&row)
        .halign(gtk::Align::Start)
        .css_classes(["flat", "add-account-disclosure"])
        .build();
    (button, chevron)
}

/// Open or fold what a disclosure toggle hides.
fn disclose(revealer: &gtk::Revealer, chevron: &gtk::Image, open: bool) {
    revealer.set_reveal_child(open);
    chevron.set_icon_name(Some(if open {
        "pan-down-symbolic"
    } else {
        "pan-end-symbolic"
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_url_normalizes_missing_scheme() {
        assert_eq!(
            normalize_feed_url("example.com/rss"),
            Some("https://example.com/rss".into())
        );
        assert_eq!(
            normalize_feed_url("http://example.com/feed"),
            Some("http://example.com/feed".into())
        );
        assert_eq!(normalize_feed_url("   "), None);
        assert_eq!(normalize_feed_url("not a url"), None);
    }
}
