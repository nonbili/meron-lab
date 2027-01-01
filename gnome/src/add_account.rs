//! Adding an account (mail via OAuth or IMAP/SMTP, chat services, or RSS/Atom
//! feeds): a tabbed dialog with a provider rail on the left and the active form
//! on the right, matching Meron's Add Account dialog in native libadwaita.

use super::accounts::{Provider, account_id, service_icon};
use super::add_account_forms::{BrowserForm, FeedForm, MailForm};
use super::chat_dialogs::ChatSignInHandle;
use super::chats::service_name;
use super::i18n::{because, fill_in, t, tf};
use super::{Mailbox, Window, is_feeds, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Which tab the Add Account dialog opens on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddAccountTab {
    Mail,
    Chat(Option<String>),
    Rss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabKind {
    Mail,
    Chat,
    Rss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MailProvider {
    OAuth,
    Custom,
}

impl Window {
    // feature: accounts.password
    // feature: accounts.autodiscover
    /// Open the Add Account dialog on the Mail tab.
    pub fn add_account(self: Rc<Self>) {
        self.add_account_on(AddAccountTab::Mail);
    }

    /// Open the Add Account dialog on a specific tab (Mail, Chat, or RSS).
    pub fn add_account_on(self: Rc<Self>, initial: AddAccountTab) {
        let fixed_hosts = self
            .server()
            .is_some_and(|server| server.has_own_mailboxes());
        let offers_oauth = self.core.offers("oauth.authorizeUrl");
        let offers_feeds = self.core.offers("account.addRss");
        let chat_services = self.chats.services.borrow().clone();
        let has_chat = !chat_services.is_empty();

        // Available top-level tabs, in Meron's order: Mail, Chat, RSS.
        let mut tabs = vec![TabKind::Mail];
        if has_chat {
            tabs.push(TabKind::Chat);
        }
        if offers_feeds {
            tabs.push(TabKind::Rss);
        }

        // Mail providers: on a Meron server with fixed mailboxes, only IMAP/SMTP
        // is offered and the left provider rail is hidden.
        let show_mail_rail = !fixed_hosts;

        let initial_tab = match &initial {
            AddAccountTab::Chat(_) if has_chat => TabKind::Chat,
            AddAccountTab::Rss if offers_feeds => TabKind::Rss,
            _ => TabKind::Mail,
        };
        let initial_chat_service = match initial {
            AddAccountTab::Chat(service) if has_chat => service,
            _ => None,
        };
        // Default to OAuth when available, otherwise IMAP/SMTP.
        let initial_mail_provider = if !fixed_hosts && offers_oauth {
            MailProvider::OAuth
        } else {
            MailProvider::Custom
        };

        let active_tab = Rc::new(Cell::new(initial_tab));
        let active_mail_provider = Rc::new(Cell::new(initial_mail_provider));
        let active_chat_service: Rc<RefCell<Option<String>>> =
            Rc::new(RefCell::new(initial_chat_service.clone()));
        let active_chat_handle: Rc<RefCell<Option<ChatSignInHandle>>> = Rc::new(RefCell::new(None));

        // ── Header & Tabs ────────────────────────────────────────────────────
        let header = adw::HeaderBar::new();

        let tab_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tab_bar.add_css_class("add-account-tabs");
        let mut tab_buttons: Vec<(TabKind, gtk::Button)> = Vec::new();
        for &kind in &tabs {
            let (icon, label) = match kind {
                TabKind::Mail => ("mail-unread-symbolic", t("accounts.setup.mailTab")),
                TabKind::Chat => ("chat-message-new-symbolic", t("chats.tab")),
                TabKind::Rss => ("application-rss+xml-symbolic", "RSS"),
            };
            let btn = tab_button(icon, label);
            tab_bar.append(&btn);
            tab_buttons.push((kind, btn));
        }

        // ── Left Provider / Service Rail ─────────────────────────────────────
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 4);
        rail.add_css_class("add-account-rail");
        rail.set_width_request(188);
        // Its labels expand, which would have it share the forms' width.
        rail.set_hexpand(false);

        let mail_rail_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let oauth_rail_btn = rail_button(
            "dialog-password-symbolic",
            "OAuth",
            Some(t("accounts.providers.oauthDescription")),
        );
        let custom_rail_btn = rail_button(
            "mail-unread-symbolic",
            "IMAP / SMTP",
            Some(t("accounts.providers.customDescription")),
        );
        mail_rail_box.append(&oauth_rail_btn);
        mail_rail_box.append(&custom_rail_btn);

        let chat_rail_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let chat_rail_buttons: Vec<(String, gtk::Button)> = chat_services
            .iter()
            .map(|service| {
                let btn = rail_button(service_icon(service), service_name(service), None);
                chat_rail_box.append(&btn);
                (service.clone(), btn)
            })
            .collect();

        rail.append(&mail_rail_box);
        rail.append(&chat_rail_box);
        let rail_sep = gtk::Separator::new(gtk::Orientation::Vertical);

        // ── Footer Buttons ───────────────────────────────────────────────────
        let cancel_btn = gtk::Button::with_label(t("buttons.cancel"));
        let save_btn = gtk::Button::builder()
            .label(t("accounts.actions.saveAccount"))
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        // Cut short rather than wider than what a narrow window has for them.
        cancel_btn.set_can_shrink(true);
        save_btn.set_can_shrink(true);
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.add_css_class("add-account-footer");
        footer.set_halign(gtk::Align::End);
        footer.append(&cancel_btn);
        footer.append(&save_btn);
        let footer_wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
        footer_wrap.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        footer_wrap.append(&footer);

        // ── Stack of Right-Hand Panels ───────────────────────────────────────
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.set_hexpand(true);
        stack.set_vexpand(true);

        let browser = BrowserForm::new(offers_oauth);
        stack.add_named(&browser.page, Some("oauth"));
        let mail = MailForm::new(self.key_file_notice(), !fixed_hosts, offers_oauth);
        stack.add_named(&mail.page, Some("custom"));

        // 3) Chat Panel ───────────────────────────────────────────────────────
        let chat_panel = gtk::Box::new(gtk::Orientation::Vertical, 14);
        chat_panel.add_css_class("add-account-pane");
        let chat_empty = gtk::Label::builder()
            .label(t("chats.pickService"))
            .halign(gtk::Align::Start)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label"])
            .build();
        let chat_body = gtk::Box::new(gtk::Orientation::Vertical, 14);
        chat_body.set_visible(false);
        chat_panel.append(&chat_empty);
        chat_panel.append(&chat_body);

        let chat_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&chat_panel)
            .build();
        stack.add_named(&chat_scroll, Some("chat"));

        // 4) RSS Panel ────────────────────────────────────────────────────────
        let existing_rss_names: Vec<String> = self
            .accounts
            .borrow()
            .iter()
            .filter(|a| is_feeds(a))
            .map(|a| str_of(a, "display_name"))
            .collect();
        let feeds = FeedForm::new(&next_rss_account_name(&existing_rss_names));
        stack.add_named(&feeds.page, Some("rss"));

        // ── Assemble Dialog Shell ────────────────────────────────────────────
        let body_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body_row.set_vexpand(true);
        body_row.append(&rail);
        body_row.append(&rail_sep);
        // The footer is the form's, so the rail keeps its full height.
        let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pane.set_hexpand(true);
        pane.append(&stack);
        pane.append(&footer_wrap);
        body_row.append(&pane);

        let content = adw::ToolbarView::new();
        content.add_top_bar(&header);
        if tabs.len() > 1 {
            let tabs_wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
            tabs_wrap.append(&tab_bar);
            tabs_wrap.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            content.add_top_bar(&tabs_wrap);
        }
        content.set_content(Some(&body_row));

        let dialog = adw::Dialog::builder()
            .title(t("accounts.actions.addAccount"))
            .content_width(720)
            .content_height(560)
            .width_request(360)
            .height_request(240)
            .child(&content)
            .build();
        // Beside the rail, the forms don't fit a narrow window: they go below.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            500.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(
            &body_row,
            "orientation",
            Some(&gtk::Orientation::Vertical.to_value()),
        );
        narrow.add_setter(
            &rail_sep,
            "orientation",
            Some(&gtk::Orientation::Horizontal.to_value()),
        );
        dialog.add_breakpoint(narrow);

        // ── State Sync (tabs, rail, footer button sensitivity) ───────────────
        let saving = Rc::new(Cell::new(false));
        let signing_in_oauth = Rc::new(Cell::new(false));

        let update_save_button: Rc<dyn Fn()> = {
            let (active_tab, active_mail_provider, saving, signing_in_oauth, save_btn, footer_wrap) = (
                active_tab.clone(),
                active_mail_provider.clone(),
                saving.clone(),
                signing_in_oauth.clone(),
                save_btn.clone(),
                footer_wrap.clone(),
            );
            let (tab_bar, rail, stack) = (tab_bar.clone(), rail.clone(), stack.clone());
            let (mail, feeds) = (mail.clone(), feeds.clone());
            Rc::new(move || {
                // Nothing else is started or edited while an account is being
                // added: the dialog closes once it is, and what was typed must
                // stay what is sent.
                let idle = !saving.get() && !signing_in_oauth.get();
                tab_bar.set_sensitive(idle);
                rail.set_sensitive(idle);
                stack.set_sensitive(idle);
                let tab = active_tab.get();
                let show_save = match tab {
                    TabKind::Mail => active_mail_provider.get() == MailProvider::Custom,
                    TabKind::Rss => true,
                    TabKind::Chat => false,
                };
                // Only a form to fill in has something to cancel or save.
                footer_wrap.set_visible(show_save);
                if !show_save {
                    // Nor can Ctrl+Enter press it.
                    save_btn.set_sensitive(false);
                    return;
                }
                let ready = match tab {
                    TabKind::Mail => mail.is_ready(),
                    TabKind::Rss => feeds.is_ready(),
                    TabKind::Chat => false,
                };
                save_btn.set_sensitive(ready && idle);
            })
        };

        let cancel_chat: Rc<dyn Fn()> = {
            let handle = active_chat_handle.clone();
            Rc::new(move || {
                if let Some(h) = handle.borrow_mut().take() {
                    h.cancel();
                }
            })
        };

        let select_chat_service: Rc<dyn Fn(Option<String>)> = {
            let w = self.clone();
            let (
                active_chat_service,
                active_chat_handle,
                cancel_chat,
                chat_rail_buttons,
                chat_empty,
                chat_body,
                dialog,
            ) = (
                active_chat_service.clone(),
                active_chat_handle.clone(),
                cancel_chat.clone(),
                chat_rail_buttons.clone(),
                chat_empty.clone(),
                chat_body.clone(),
                dialog.downgrade(),
            );
            Rc::new(move |service: Option<String>| {
                let same = *active_chat_service.borrow() == service
                    && active_chat_handle.borrow().is_some();
                if same {
                    return;
                }
                cancel_chat();
                active_chat_service.replace(service.clone());
                for (id, btn) in &chat_rail_buttons {
                    if service.as_deref() == Some(id.as_str()) {
                        btn.add_css_class("active");
                    } else {
                        btn.remove_css_class("active");
                    }
                }
                match service {
                    Some(service) => {
                        chat_empty.set_visible(false);
                        chat_body.set_visible(true);
                        let closing = dialog.clone();
                        let handle = w.mount_chat_sign_in(&service, &chat_body, move || {
                            if let Some(dialog) = closing.upgrade() {
                                dialog.close();
                            }
                        });
                        active_chat_handle.replace(Some(handle));
                    }
                    None => {
                        chat_empty.set_visible(true);
                        chat_body.set_visible(false);
                    }
                }
            })
        };

        let sync_view: Rc<dyn Fn()> = {
            let (
                active_tab,
                active_mail_provider,
                tab_buttons,
                rail,
                rail_sep,
                mail_rail_box,
                chat_rail_box,
                oauth_rail_btn,
                custom_rail_btn,
                stack,
                update_save_button,
            ) = (
                active_tab.clone(),
                active_mail_provider.clone(),
                tab_buttons.clone(),
                rail.clone(),
                rail_sep.clone(),
                mail_rail_box.clone(),
                chat_rail_box.clone(),
                oauth_rail_btn.clone(),
                custom_rail_btn.clone(),
                stack.clone(),
                update_save_button.clone(),
            );
            Rc::new(move || {
                let tab = active_tab.get();
                let provider = active_mail_provider.get();
                for (kind, btn) in &tab_buttons {
                    if *kind == tab {
                        btn.add_css_class("active");
                    } else {
                        btn.remove_css_class("active");
                    }
                }
                let show_rail = match tab {
                    TabKind::Mail => show_mail_rail,
                    TabKind::Chat => has_chat,
                    TabKind::Rss => false,
                };
                rail.set_visible(show_rail);
                rail_sep.set_visible(show_rail);
                mail_rail_box.set_visible(tab == TabKind::Mail);
                chat_rail_box.set_visible(tab == TabKind::Chat);

                if provider == MailProvider::OAuth {
                    oauth_rail_btn.add_css_class("active");
                    custom_rail_btn.remove_css_class("active");
                } else {
                    custom_rail_btn.add_css_class("active");
                    oauth_rail_btn.remove_css_class("active");
                }

                let page = match tab {
                    TabKind::Mail => match provider {
                        MailProvider::OAuth => "oauth",
                        MailProvider::Custom => "custom",
                    },
                    TabKind::Chat => "chat",
                    TabKind::Rss => "rss",
                };
                stack.set_visible_child_name(page);
                update_save_button();
            })
        };

        // Wire top tabs.
        for (kind, btn) in &tab_buttons {
            let kind = *kind;
            let (active_tab, sync_view, cancel_chat, active_chat_service, select_chat_service) = (
                active_tab.clone(),
                sync_view.clone(),
                cancel_chat.clone(),
                active_chat_service.clone(),
                select_chat_service.clone(),
            );
            btn.connect_clicked(move |_| {
                if active_tab.get() == kind {
                    return;
                }
                if active_tab.get() == TabKind::Chat {
                    cancel_chat();
                }
                active_tab.set(kind);
                sync_view();
                if kind == TabKind::Chat {
                    let chosen = active_chat_service.borrow().clone();
                    select_chat_service(chosen);
                }
            });
        }

        // Wire Mail provider rail.
        {
            let (active_mail_provider, sync_view) =
                (active_mail_provider.clone(), sync_view.clone());
            oauth_rail_btn.connect_clicked(move |_| {
                active_mail_provider.set(MailProvider::OAuth);
                sync_view();
            });
        }
        {
            let (active_mail_provider, sync_view, mail) = (
                active_mail_provider.clone(),
                sync_view.clone(),
                mail.clone(),
            );
            custom_rail_btn.connect_clicked(move |_| {
                active_mail_provider.set(MailProvider::Custom);
                sync_view();
                mail.email.grab_focus();
            });
        }

        // Wire Chat service rail.
        for (service, btn) in &chat_rail_buttons {
            let (service, select_chat_service) = (service.clone(), select_chat_service.clone());
            btn.connect_clicked(move |_| {
                select_chat_service(Some(service.clone()));
            });
        }

        // ── OAuth Sign-In Flow ───────────────────────────────────────────────
        // feature: accounts.oauth
        let start_oauth: Rc<dyn Fn(&'static Provider)> = {
            let w = self.clone();
            let (dialog, signing_in_oauth, browser, mail, update_save_button) = (
                dialog.clone(),
                signing_in_oauth.clone(),
                browser.clone(),
                mail.clone(),
                update_save_button.clone(),
            );
            Rc::new(move |provider: &'static Provider| {
                if !offers_oauth || signing_in_oauth.replace(true) {
                    return;
                }
                update_save_button();
                browser.wait_for(provider);
                let hint = Some(mail.address()).filter(|address| address.contains('@'));
                let hint = hint.unwrap_or_default();
                let done = {
                    let (signing_in_oauth, browser, update_save_button) = (
                        signing_in_oauth.clone(),
                        browser.clone(),
                        update_save_button.clone(),
                    );
                    move || {
                        signing_in_oauth.set(false);
                        update_save_button();
                        browser.ready_again();
                    }
                };
                let (w, dialog, browser) = (w.clone(), dialog.clone(), browser.clone());
                glib::spawn_future_local(async move {
                    let failed = |message: String| {
                        done();
                        browser.show_error(&message);
                    };
                    let signed_in = w.browser_sign_in(provider.id, &hint, &Value::Null).await;
                    let profile = match signed_in {
                        Ok(Some(profile)) => profile,
                        Ok(None) => return done(),
                        Err(err) => return failed(err),
                    };
                    if dialog.parent().is_none() {
                        return;
                    }
                    browser.finishing();
                    let address = profile["email"].as_str().unwrap_or_default().to_string();
                    if w.has_account(&address) {
                        return failed(t("accounts.alreadyAdded").into());
                    }
                    let id = account_id(&address);
                    match w.connect_signed_in(provider.id, &profile, &id).await {
                        Ok(()) => w.account_added(&dialog, &address),
                        Err(err) => failed(because(t("mobile.status.addAccountFailed"), &err)),
                    }
                });
            })
        };

        for (provider, btn) in &browser.buttons {
            let (provider, start_oauth) = (*provider, start_oauth.clone());
            btn.connect_clicked(move |_| start_oauth(provider));
        }

        // "Sign in with Google/Outlook" button inside IMAP/SMTP sign-in hint card.
        {
            let (active_mail_provider, sync_view, start_oauth) = (
                active_mail_provider.clone(),
                sync_view.clone(),
                start_oauth.clone(),
            );
            let form = Rc::downgrade(&mail);
            mail.sign_in_hint_btn.connect_clicked(move |_| {
                let Some(provider) = form.upgrade().and_then(|form| form.hinted_provider()) else {
                    return;
                };
                active_mail_provider.set(MailProvider::OAuth);
                sync_view();
                start_oauth(provider);
            });
        }

        // The servers are looked up as the address is left, or entered.
        let focus = gtk::EventControllerFocus::new();
        {
            let (w, mail, saving) = (self.clone(), mail.clone(), saving.clone());
            focus.connect_leave(move |_| {
                // Saving looks it up itself, and waits for that one.
                if !saving.get() {
                    glib::spawn_future_local(mail.discover(&w));
                }
            });
        }
        mail.email.add_controller(focus);
        {
            let (w, form) = (self.clone(), mail.clone());
            mail.email.connect_entry_activated(move |_| {
                glib::spawn_future_local(form.discover(&w));
            });
        }

        // Accounts the desktop has, to fill in the form of a mail server with.
        if !fixed_hosts {
            for panel in [&browser.panel, &mail.panel] {
                let (here, active_mail_provider, sync_view) = (
                    Rc::downgrade(&self),
                    active_mail_provider.clone(),
                    Rc::downgrade(&sync_view),
                );
                let form = Rc::downgrade(&mail);
                let online = self.online_accounts(
                    move |account| {
                        here.upgrade().is_some_and(|w| {
                            let mail = account.mail.as_ref();
                            mail.is_some_and(|mail| !w.has_account(&mail.email))
                        })
                    },
                    move |account| {
                        if let (Some(form), Some(sync_view)) = (form.upgrade(), sync_view.upgrade())
                        {
                            active_mail_provider.set(MailProvider::Custom);
                            form.fill_from(account);
                            sync_view();
                        }
                    },
                );
                panel.prepend(&online);
            }
        }

        // What is typed decides whether it can be saved, and Enter in a form's
        // last field saves it.
        for entry in [
            mail.email.upcast_ref::<gtk::Editable>(),
            mail.password.upcast_ref(),
            mail.username.upcast_ref(),
            feeds.name.upcast_ref(),
            feeds.url.upcast_ref(),
        ] {
            let update = update_save_button.clone();
            entry.connect_changed(move |_| update());
        }
        for entry in [mail.password.upcast_ref::<adw::EntryRow>(), &feeds.url] {
            let save_btn = save_btn.clone();
            entry.connect_entry_activated(move |_| {
                if save_btn.is_sensitive() {
                    save_btn.emit_clicked();
                }
            });
        }

        // ── Save Account Action (IMAP/SMTP and RSS) ──────────────────────────
        {
            let w = self.clone();
            let (active_tab, dialog, mail, feeds) = (
                active_tab.clone(),
                dialog.clone(),
                mail.clone(),
                feeds.clone(),
            );
            let saving = Saving {
                on: saving.clone(),
                button: save_btn.clone(),
                follow: update_save_button.clone(),
            };
            save_btn.connect_clicked(move |_| {
                if saving.on.get() {
                    return;
                }
                match active_tab.get() {
                    TabKind::Mail => w.save_mail_account(&dialog, &mail, &saving),
                    TabKind::Rss => w.save_feed_account(&dialog, &feeds, &saving),
                    TabKind::Chat => {}
                }
            });
        }

        super::forms::submit_on_shortcut(&content, &save_btn);

        // Cancel & close cleanup.
        {
            let closing = dialog.downgrade();
            cancel_btn.connect_clicked(move |_| {
                if let Some(dialog) = closing.upgrade() {
                    dialog.close();
                }
            });
        }
        {
            let cancel_chat = cancel_chat.clone();
            dialog.connect_closed(move |_| {
                cancel_chat();
            });
        }

        // Initial render.
        sync_view();
        if initial_tab == TabKind::Chat {
            select_chat_service(initial_chat_service);
        }
        dialog.present(Some(&self.front()));
        if initial_tab == TabKind::Mail && initial_mail_provider == MailProvider::Custom {
            mail.email.grab_focus();
        } else if initial_tab == TabKind::Rss {
            feeds.url.grab_focus();
        }
    }

    fn account_added(self: &Rc<Self>, dialog: &adw::Dialog, address: &str) {
        dialog.close();
        self.say_in_front(&tf("mobile.status.accountAdded", &[("account", &address)]));
        self.clone().load_accounts();
    }

    /// Add the mail account filled in, closing the dialog once it connects.
    fn save_mail_account(
        self: &Rc<Self>,
        dialog: &adw::Dialog,
        form: &Rc<MailForm>,
        saving: &Saving,
    ) {
        let address = form.address();
        if self.has_account(&address) {
            form.show_error(t("accounts.alreadyAdded"));
            return;
        }
        saving.begin();
        form.hide_error();
        let (w, dialog, form, saving) =
            (self.clone(), dialog.clone(), form.clone(), saving.clone());
        glib::spawn_future_local(async move {
            form.discover(&w).await;
            let password = match form.password_from() {
                Some(account) => account.mail_password().await,
                None if form.password.text().is_empty() => Err(fill_in("profiles.password")),
                None => Ok(form.password.text().to_string()),
            };
            let password = match password {
                Ok(password) => password,
                Err(err) => {
                    saving.end();
                    form.show_error(&err);
                    return;
                }
            };
            let connect = form.connect_params(&account_id(&address), &address, &password);
            let result = w.connect_account(connect).await;
            saving.end();
            match result {
                Ok(_) => w.account_added(&dialog, &address),
                Err(err) => {
                    form.show_error(&because(t("web.signIn.failed"), &err));
                    form.set_advanced_open(true);
                }
            }
        });
    }

    /// Add the account of feeds filled in, and show it.
    fn save_feed_account(
        self: &Rc<Self>,
        dialog: &adw::Dialog,
        form: &Rc<FeedForm>,
        saving: &Saving,
    ) {
        saving.begin();
        form.hide_error();
        let (params, feed_url, fetch_full) = (form.params(), form.feed_url(), form.fetches_full());
        let (w, dialog, form, saving) =
            (self.clone(), dialog.clone(), form.clone(), saving.clone());
        glib::spawn_future_local(async move {
            let result = w.core.call("account.addRss", params).await;
            saving.end();
            let added = match result {
                Ok(added) => added,
                Err(err) => return form.show_error(&err),
            };
            let account = &added["account"];
            let id = str_of(account, "id");
            let label = str_of(account, "display_name");
            let sync = (!id.is_empty() && !feed_url.is_empty() && fetch_full)
                .then(|| json!({ "account_id": id }));
            dialog.close();
            if w.settings_open() {
                w.say_in_front(&tf("mobile.status.accountAdded", &[("account", &label)]));
            } else {
                w.mailbox.replace(Mailbox::Account {
                    id,
                    name: label,
                    feeds: true,
                });
                w.folder.replace(super::Shown::Role(&super::FOLDERS[0]));
                w.account_folders.replace(None);
                w.show_board(false);
            }
            w.clone().load_accounts();
            // The full articles come with a check, which can take a while.
            if let Some(params) = sync {
                let _ = w.core.call("mail.sync", params).await;
                w.clone().reload_quiet();
            }
        });
    }
}

/// Whether an account is being saved, as the dialog shows it.
#[derive(Clone)]
struct Saving {
    on: Rc<Cell<bool>>,
    button: gtk::Button,
    /// Shows what can be done meanwhile.
    follow: Rc<dyn Fn()>,
}

impl Saving {
    fn begin(&self) {
        self.on.set(true);
        self.button.set_label(t("contacts.notesSaving"));
        (self.follow)();
    }

    fn end(&self) {
        self.on.set(false);
        self.button.set_label(t("accounts.actions.saveAccount"));
        (self.follow)();
    }
}

/// Next available default name for a new RSS account ("Feeds", "Feeds 2", ...),
/// matching Meron's `nextRssAccountDisplayName`.
fn next_rss_account_name(existing_names: &[String]) -> String {
    let taken = |candidate: &str| {
        existing_names
            .iter()
            .any(|name| name.trim().eq_ignore_ascii_case(candidate))
    };
    if !taken(t("sync.categories.rss")) {
        return t("sync.categories.rss").to_string();
    }
    for n in 2.. {
        let candidate = format!("{} {n}", t("sync.categories.rss"));
        if !taken(&candidate) {
            return candidate;
        }
    }
    t("sync.categories.rss").to_string()
}

/// A tab button in the top account-type bar.
fn tab_button(icon_name: &str, title: &str) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.set_halign(gtk::Align::Center);
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(15);
    let text = gtk::Label::new(Some(title));
    content.append(&icon);
    content.append(&text);
    gtk::Button::builder()
        .child(&content)
        .css_classes(["flat", "add-account-tab"])
        .build()
}

/// A provider or chat-service button in the left navigation rail.
fn rail_button(icon_name: &str, title: &str, description: Option<&str>) -> gtk::Button {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    // The image is the tile itself: it centers the icon, where a box would
    // pack it to the start.
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(16);
    icon.set_valign(gtk::Align::Center);
    icon.add_css_class("add-account-rail-icon");

    let text = gtk::Box::new(gtk::Orientation::Vertical, 1);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    let label = gtk::Label::builder()
        .label(title)
        .halign(gtk::Align::Start)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["add-account-rail-title"])
        .build();
    text.append(&label);
    if let Some(desc) = description {
        let sub = gtk::Label::builder()
            .label(desc)
            .halign(gtk::Align::Start)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        text.append(&sub);
    }

    row.append(&icon);
    row.append(&text);
    gtk::Button::builder()
        .child(&row)
        .css_classes(["flat", "add-account-rail-item"])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_account_name_increments_when_taken() {
        assert_eq!(next_rss_account_name(&[]), "RSS feeds");
        assert_eq!(next_rss_account_name(&["RSS feeds".into()]), "RSS feeds 2");
        assert_eq!(
            next_rss_account_name(&["rss feeds".into(), "RSS feeds 2".into()]),
            "RSS feeds 3"
        );
    }
}
