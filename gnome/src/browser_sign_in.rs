//! The dialog shown while signing in with Google or Microsoft goes on in the
//! browser: for a mail account, or for a Google account's calendars, contacts
//! or tasks. Signed in on another computer, whose browser then finds no Meron
//! to come back to, the address it ended on can be pasted here.

use super::sign_in::{Loopback, answer_at, challenge, random_token};
use super::{Window, open_uri};
use adw::prelude::*;
use serde_json::{Value, json};
use std::rc::Rc;

impl Window {
    /// Sign in with `provider`, the core's name for it or for one of
    /// Google's services, which people know as `name`. The account's tokens
    /// and address, or None when given up. `scopes` are those the core asked
    /// the sign-in to cover.
    pub async fn browser_sign_in(
        self: &Rc<Self>,
        provider: &str,
        name: &str,
        hint: &str,
        scopes: &Value,
    ) -> Result<Option<Value>, String> {
        let start = |err: String| format!("Couldn't start the sign-in: {err}");
        let (state, verifier) = (random_token(), random_token());
        let (loopback, answer) =
            Loopback::start(state.clone()).map_err(|err| start(err.to_string()))?;
        let redirect_uri = loopback.redirect_uri();
        let mut request = json!({
            "provider": provider,
            "redirect_uri": redirect_uri,
            "state": state,
            "code_challenge": challenge(&verifier),
            "login_hint": hint,
        });
        if scopes.is_array() {
            request["scopes"] = scopes.clone();
        }
        let asked = self.core.call("oauth.authorizeUrl", request).await;
        let url = asked.map_err(start)?["url"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let page = adw::StatusPage::builder()
            .icon_name("web-browser-symbolic")
            .title("Continue in Your Browser")
            .description(format!(
                "Sign in with {name} in the browser, then come back here."
            ))
            .build();
        let again = gtk::Button::builder()
            .label("Open Browser Again")
            .css_classes(["pill"])
            .halign(gtk::Align::Center)
            .build();
        // feature: accounts.oauth-paste
        let pasted = adw::EntryRow::builder()
            .title("Address the Browser Ended On")
            .show_apply_button(true)
            .build();
        let elsewhere = adw::ExpanderRow::builder()
            .title("Signed In on Another Computer?")
            .build();
        elsewhere.add_row(&pasted);
        let copy = adw::ButtonRow::builder()
            .title("Copy Sign-In Address")
            .build();
        elsewhere.add_row(&copy);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.append(&elsewhere);
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 24);
        choices.append(&again);
        choices.append(&list);
        page.set_child(Some(&choices));
        let banner = adw::Banner::new("That address isn't from this sign-in.");
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.add_top_bar(&banner);
        view.set_content(Some(&page));
        let dialog = adw::Dialog::builder()
            .title("Sign In")
            .content_width(420)
            .content_height(520)
            .child(&view)
            .build();
        let (window, address) = (self.window.clone(), url.clone());
        again.connect_clicked(move |_| open_uri(&window, &address));
        let address = url.clone();
        copy.connect_activated(move |row| row.clipboard().set_text(&address));
        let loopback = Rc::new(loopback);
        let handing = loopback.clone();
        pasted.connect_apply(move |row| {
            let answer = answer_at(&row.text())
                .filter(|answer| answer.get("state").is_some_and(|given| *given == state));
            banner.set_revealed(answer.is_none());
            if let Some(answer) = answer {
                handing.answer(answer);
            }
        });
        // Closed, the sign-in is given up: whoever waits is told.
        let ending = loopback.clone();
        dialog.connect_closed(move |_| ending.stop());
        dialog.present(Some(&self.front()));
        open_uri(&self.window, &url);

        let Ok(answer) = answer.recv().await else {
            return Ok(None);
        };
        page.set_title("Signing In…");
        page.set_description(None);
        choices.set_visible(false);
        let result = match answer.get("code").filter(|_| !answer.contains_key("error")) {
            Some(code) => {
                let exchange = json!({
                    "provider": provider,
                    "code": code,
                    "code_verifier": verifier,
                    "redirect_uri": redirect_uri,
                });
                let profile = self.core.call("oauth.exchangeCode", exchange).await;
                profile
                    .map(Some)
                    .map_err(|err| format!("Couldn't sign in: {err}"))
            }
            None => Err(format!("{name} didn't sign you in. Try again.")),
        };
        // Closed meanwhile: given up after all.
        if dialog.parent().is_none() {
            return Ok(None);
        }
        dialog.force_close();
        result
    }

    /// Connect one of a Google account's services through `method`: with the
    /// access Meron already has where it covers it, else by signing in. None
    /// when given up.
    pub async fn connect_google(
        self: &Rc<Self>,
        provider: &str,
        method: &str,
        email: &str,
        account_id: &str,
    ) -> Result<Option<Value>, String> {
        let email = email.trim();
        let mut params = json!({ "email": email, "account_id": account_id });
        let answer = self.core.call(method, params.clone()).await?;
        if answer["needs_sign_in"] != true {
            return Ok(Some(answer));
        }
        let profile = self
            .browser_sign_in(provider, "Google", email, &answer["scopes"])
            .await?;
        let Some(profile) = profile else {
            return Ok(None);
        };
        let signed_in = profile["email"].as_str().unwrap_or_default().trim();
        if !signed_in.eq_ignore_ascii_case(email) {
            return Err(format!("Sign in as {email}, not {signed_in}."));
        }
        params["email"] = json!(signed_in);
        for key in ["access_token", "refresh_token", "expires_in", "scope"] {
            params[key] = profile[key].clone();
        }
        self.core.call(method, params).await.map(Some)
    }
}
