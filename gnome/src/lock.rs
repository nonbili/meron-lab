//! The lock on a message being written: whether it goes out encrypted, and
//! signed. As in Meron, a message with text from encrypted mail never loses
//! its lock by itself: it stays on, and holds up the send, until everyone has
//! a key or the user takes it off. Others are locked when everyone has a key.

use super::compose::{bare_address, split_addresses};
use super::i18n::{t, tf};
use super::{Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Preference: lock new mail once everyone it goes to has a key.
pub const WHEN_POSSIBLE: &str = "encrypt_when_possible";

/// How long typing has to pause before the keys are looked at again.
const PAUSE: Duration = Duration::from_millis(250);

/// What a message holds that must not go out in the clear by accident.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Guard {
    #[default]
    Nothing,
    /// It answers encrypted mail.
    Reply,
    /// The text of encrypted mail, passed on.
    Forward,
    /// The text of encrypted mail, taken into a new message.
    Copied,
    /// A draft that was saved encrypted.
    Draft,
}

impl Guard {
    /// Whether the message holds decrypted text, so it only goes out encrypted.
    fn stays(self) -> bool {
        matches!(self, Guard::Forward | Guard::Copied)
    }
}

/// How a message being written is protected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Secrecy {
    pub guard: Guard,
    /// Encrypted, which also signs it.
    pub on: bool,
    /// Taken off by the user, so not put on again by itself.
    pub user_off: bool,
    /// The user's own choice for this message; the account's when none.
    pub sign: Option<bool>,
}

impl Secrecy {
    /// For a message about `message`: locked when that was encrypted.
    pub fn about(message: Option<&Value>, guard: Guard) -> Secrecy {
        if message.is_some_and(|message| message["crypto"]["encrypted"] == true) {
            Secrecy {
                guard,
                on: true,
                ..Secrecy::default()
            }
        } else {
            Secrecy::default()
        }
    }

    /// What the core needs to hear.
    pub fn add_to(&self, params: &mut Value) {
        if self.on || self.guard.stays() {
            params["encrypt"] = json!(true);
            return;
        }
        // Said only where the user, or an account without a key, settled it:
        // otherwise the core decides, on the safe side.
        if self.user_off || self.guard != Guard::Nothing {
            params["plain"] = json!(true);
        }
        if let Some(sign) = self.sign {
            params["sign"] = json!(sign);
        }
    }
}

/// What the core knows of the keys for a message.
#[derive(Clone, Debug, Default, PartialEq)]
struct Keys {
    /// The account it goes out from encrypts.
    enabled: bool,
    own_unusable: bool,
    sign_plain: bool,
    /// Who has no key.
    missing: Vec<String>,
    /// Whose key isn't the one last written to, and which it is now.
    changed: Vec<(String, String)>,
}

impl Keys {
    fn of(answer: &Value) -> Keys {
        let list = |key: &str| answer[key].as_array().cloned().unwrap_or_default();
        Keys {
            enabled: answer["enabled"] == true,
            own_unusable: answer["own_key_unusable"] == true,
            sign_plain: answer["sign_plain"] == true,
            missing: list("missing").iter().map(|m| str_of(m, "addr")).collect(),
            changed: list("changed")
                .iter()
                .map(|c| (str_of(c, "addr"), str_of(c, "current")))
                .collect(),
        }
    }

    fn work(&self) -> bool {
        self.enabled && !self.own_unusable && self.missing.is_empty()
    }
}

/// What a press on the lock does.
#[derive(Debug, PartialEq)]
enum Press {
    LookUp,
    On,
    Off,
    /// Off, once the user confirms what this says.
    Ask(&'static str),
    Nothing,
}

#[derive(Default)]
struct State {
    secrecy: Secrecy,
    keys: Option<Keys>,
    /// Keys were looked for from here: found, they lock the message.
    looked: bool,
}

impl State {
    /// Put the lock on or off where the keys decide it.
    fn settle(&mut self, when_possible: bool, someone: bool) {
        let Some(keys) = &self.keys else { return };
        let secrecy = &mut self.secrecy;
        if keys.enabled && secrecy.guard != Guard::Nothing && !secrecy.user_off {
            // Gone only while an account without encryption was picked.
            secrecy.on = true;
        }
        if secrecy.on {
            // A forward's text can't go out in the clear at all. A reply
            // quotes nothing here, and goes out without a lock where the
            // account has none to give.
            let given_up = if keys.enabled {
                secrecy.guard == Guard::Nothing && !keys.own_unusable && !keys.missing.is_empty()
            } else {
                !secrecy.guard.stays() && secrecy.guard != Guard::Draft
            };
            if given_up {
                secrecy.on = false;
            }
        } else if keys.work() && someone && (self.looked || (when_possible && !secrecy.user_off)) {
            self.looked = false;
            secrecy.on = true;
        }
    }

    fn press(&self) -> Press {
        let secrecy = &self.secrecy;
        let Some(keys) = &self.keys else {
            return Press::Nothing;
        };
        let guarded = secrecy.guard != Guard::Nothing;
        if keys.enabled
            && !keys.own_unusable
            && !keys.missing.is_empty()
            && (!secrecy.on || (guarded && !self.looked))
        {
            return Press::LookUp;
        }
        if !secrecy.on {
            return if keys.work() {
                Press::On
            } else {
                Press::Nothing
            };
        }
        match secrecy.guard {
            Guard::Forward | Guard::Copied => Press::Nothing,
            Guard::Reply => Press::Ask(t("crypto.toggle.offMessage")),
            Guard::Draft => Press::Ask(t("crypto.toggle.offDraftMessage")),
            Guard::Nothing => Press::Off,
        }
    }

    /// Why it can't go out as it is.
    fn held_up(&self) -> Option<String> {
        if !self.secrecy.on {
            return None;
        }
        let Some(keys) = &self.keys else {
            return Some(t("crypto.keysUnchecked").into());
        };
        if !keys.enabled {
            return Some(match self.secrecy.guard {
                Guard::Forward => t("crypto.toggle.forwardLocked").into(),
                Guard::Copied => t("crypto.toggle.decryptedLocked").into(),
                _ => t("crypto.draftNeedsKey").into(),
            });
        }
        if keys.own_unusable {
            return Some(t("crypto.toggle.ownKeyUnusable").into());
        }
        (!keys.missing.is_empty()).then(|| no_key(&keys.missing))
    }

    fn title(&self) -> String {
        let secrecy = &self.secrecy;
        let Some(keys) = &self.keys else {
            return t("crypto.account.title").into();
        };
        if !keys.enabled && !secrecy.on {
            return t("crypto.toggle.accountOff").into();
        }
        if let Some(why) = self.held_up() {
            return if self.press() == Press::LookUp {
                format!("{why}. {}", t("crypto.toggle.clickToLookUp"))
            } else {
                why
            };
        }
        if secrecy.on {
            if !keys.changed.is_empty() {
                let who: Vec<&str> = keys.changed.iter().map(|(who, _)| who.as_str()).collect();
                return tf(
                    "crypto.toggle.keyChanged",
                    &[("addresses", &who.join(", "))],
                );
            }
            return match secrecy.guard {
                Guard::Forward => t("crypto.toggle.forwardLocked").into(),
                Guard::Copied => t("crypto.toggle.decryptedLocked").into(),
                _ => t("crypto.toggle.on").into(),
            };
        }
        if keys.own_unusable {
            return t("crypto.toggle.ownKeyUnusable").into();
        }
        if !keys.missing.is_empty() {
            return format!(
                "{}. {}",
                no_key(&keys.missing),
                t("crypto.toggle.clickToLookUp")
            );
        }
        t("crypto.toggle.off").into()
    }
}

fn no_key(who: &[String]) -> String {
    tf("crypto.toggle.noKey", &[("addresses", &who.join(", "))])
}

/// Whom a message goes to, and from where.
#[derive(Default)]
pub struct Route {
    pub account: String,
    pub from: String,
    /// The recipients' fields as written.
    pub to: Vec<String>,
    pub in_reply_to: String,
}

impl Route {
    fn addresses(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for entry in self.to.iter().flat_map(|field| split_addresses(field)) {
            let address = bare_address(&entry).trim().to_lowercase();
            if address.contains('@') && !all.contains(&address) {
                all.push(address);
            }
        }
        all
    }
}

/// Told of a change, and whether it came by itself.
type Changed = Rc<dyn Fn(bool)>;

type Told = Rc<dyn Fn()>;

pub struct Lock {
    w: Weak<Window>,
    state: RefCell<State>,
    route: Box<dyn Fn() -> Route>,
    changed: RefCell<Option<Changed>>,
    lock: gtk::Button,
    sign: gtk::Button,
    /// Whose keys changed, each with a way to verify the new one.
    notes: gtk::Box,
    timer: RefCell<Option<glib::SourceId>>,
    /// Counts the questions to the core, so a late answer changes nothing.
    asked: Cell<u64>,
    /// Whether it answers encrypted mail was asked.
    parent_known: Cell<bool>,
    /// The user put it on or took it off.
    chosen: Cell<bool>,
    /// Hears when keys change elsewhere.
    watch: RefCell<Option<Told>>,
}

impl Lock {
    /// The lock of a message protected as `secrecy` so far, going where
    /// `route` says.
    pub fn new(w: &Rc<Window>, secrecy: Secrecy, route: impl Fn() -> Route + 'static) -> Rc<Lock> {
        let button = || {
            gtk::Button::builder()
                .css_classes(["flat", "circular"])
                .valign(gtk::Align::Center)
                .visible(false)
                .build()
        };
        let this = Rc::new(Lock {
            w: Rc::downgrade(w),
            state: RefCell::new(State {
                secrecy,
                ..State::default()
            }),
            route: Box::new(route),
            changed: RefCell::default(),
            lock: button(),
            sign: button(),
            notes: gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .visible(false)
                .build(),
            timer: RefCell::default(),
            asked: Cell::new(0),
            parent_known: Cell::new(false),
            chosen: Cell::new(false),
            watch: RefCell::default(),
        });
        this.sign.set_icon_name("application-certificate-symbolic");
        let weak = Rc::downgrade(&this);
        this.lock.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.pressed();
            }
        });
        let weak = Rc::downgrade(&this);
        this.sign.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                let signs = this.signs();
                this.state.borrow_mut().secrecy.sign = Some(!signs);
                this.show();
                this.tell(false);
            }
        });
        let weak = Rc::downgrade(&this);
        let watch: Told = Rc::new(move || {
            if let Some(this) = weak.upgrade() {
                this.check();
            }
        });
        w.watch_keys(&watch);
        this.watch.replace(Some(watch));
        this.check();
        this
    }

    pub fn buttons(&self) -> [&gtk::Button; 2] {
        [&self.sign, &self.lock]
    }

    pub fn notes(&self) -> &gtk::Box {
        &self.notes
    }

    pub fn secrecy(&self) -> Secrecy {
        self.state.borrow().secrecy.clone()
    }

    /// Whether the user put the lock on or took it off.
    pub fn is_chosen(&self) -> bool {
        self.chosen.get()
    }

    /// Hear when the lock or the signature changes, and whether by itself
    /// rather than by the user.
    pub fn connect_changed(&self, told: impl Fn(bool) + 'static) {
        self.changed.replace(Some(Rc::new(told)));
    }

    /// Start over, as for the next reply.
    pub fn restart(self: &Rc<Self>, secrecy: Secrecy) {
        {
            let mut state = self.state.borrow_mut();
            state.secrecy = secrecy;
            state.looked = false;
        }
        self.parent_known.set(false);
        self.chosen.set(false);
        self.check();
    }

    fn signs(&self) -> bool {
        let state = self.state.borrow();
        let usual = state.keys.as_ref().is_some_and(|keys| keys.sign_plain);
        state.secrecy.on || state.secrecy.sign.unwrap_or(usual)
    }

    fn tell(&self, by_itself: bool) {
        let told = self.changed.borrow().clone();
        if let Some(told) = told {
            told(by_itself);
        }
    }

    /// Who it goes to changed.
    pub fn rerouted(self: &Rc<Self>) {
        if let Some(old) = self.timer.take() {
            old.remove();
        }
        let weak = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(PAUSE, move || {
            if let Some(this) = weak.upgrade() {
                this.timer.take();
                this.check();
            }
        });
        self.timer.replace(Some(source));
    }

    fn check(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Some(this) = this.upgrade() {
                let _ = this.ask_keys().await;
            }
        });
    }

    // feature: pgp.recipients
    /// Look at the keys, and settle the lock by them. None when overtaken by a
    /// later look, which this one then says nothing of.
    async fn ask_keys(&self) -> Option<Result<(), String>> {
        let Some(w) = self.w.upgrade() else {
            return Some(Ok(()));
        };
        let asked = self.asked.get() + 1;
        self.asked.set(asked);
        let route = (self.route)();
        self.learn_parent(&w, &route).await;
        let addresses = route.addresses();
        let params = json!({
            "account": route.account,
            "addrs": addresses,
            "from": route.from,
        });
        let answer = w.core.call("pgp.keys.forRecipients", params).await;
        if self.asked.get() != asked {
            return None;
        }
        let before = self.secrecy();
        // Asked for by looking for keys, it is the user's doing.
        let by_itself = !self.state.borrow().looked;
        {
            let mut state = self.state.borrow_mut();
            state.keys = answer.as_ref().ok().map(Keys::of);
            state.settle(w.locks_when_possible.get(), !addresses.is_empty());
        }
        self.show();
        if self.secrecy() != before {
            self.tell(by_itself);
        }
        Some(answer.map(drop))
    }

    // feature: pgp.reply-encrypted
    /// A reply may answer encrypted mail that isn't shown as such here: a
    /// draft another app left, or mail whose key came or went.
    async fn learn_parent(&self, w: &Window, route: &Route) {
        let guard = self.state.borrow().secrecy.guard;
        if guard != Guard::Nothing || route.in_reply_to.trim().is_empty() || self.parent_known.get()
        {
            return;
        }
        let params = json!({ "account": route.account, "in_reply_to": route.in_reply_to });
        if let Ok(answer) = w.core.call("pgp.reply.encrypted", params).await {
            self.parent_known.set(true);
            {
                let mut state = self.state.borrow_mut();
                if answer["encrypted"] != true || state.secrecy.guard != Guard::Nothing {
                    return;
                }
                state.secrecy.guard = Guard::Reply;
                state.secrecy.on = !state.secrecy.user_off;
            }
            self.tell(true);
        }
    }

    fn show(&self) {
        let state = self.state.borrow();
        let keys = state.keys.clone().unwrap_or_default();
        let on = state.secrecy.on;
        self.lock
            .set_visible(keys.enabled || on || state.secrecy.guard != Guard::Nothing);
        self.lock.set_icon_name(if on {
            "channel-secure-symbolic"
        } else {
            "channel-insecure-symbolic"
        });
        let title = state.title();
        self.lock.set_tooltip_text(Some(&title));
        self.lock
            .update_property(&[gtk::accessible::Property::Label(&title)]);
        let doubtful = on && (state.held_up().is_some() || !keys.changed.is_empty());
        for (class, wanted) in [
            (
                "warning",
                doubtful || (!on && state.secrecy.guard != Guard::Nothing),
            ),
            ("accent", on && !doubtful),
        ] {
            if wanted {
                self.lock.add_css_class(class);
            } else {
                self.lock.remove_css_class(class);
            }
        }
        drop(state);

        let signs = self.signs();
        self.sign.set_visible(keys.enabled && !keys.own_unusable);
        // Encrypted mail is always signed.
        self.sign.set_sensitive(!on);
        let title = match (on, signs) {
            (true, _) => t("crypto.sign.encrypted"),
            (_, true) => t("crypto.sign.on"),
            _ => t("crypto.sign.off"),
        };
        self.sign.set_tooltip_text(Some(title));
        self.sign
            .update_property(&[gtk::accessible::Property::Label(title)]);
        if signs {
            self.sign.add_css_class("accent");
        } else {
            self.sign.remove_css_class("accent");
        }

        while let Some(old) = self.notes.first_child() {
            self.notes.remove(&old);
        }
        for (who, key) in keys.changed.iter().filter(|_| on) {
            self.notes.append(&self.changed_note(who, key));
        }
        // Empty, it would still take the spacing around it.
        self.notes.set_visible(self.notes.first_child().is_some());
    }

    fn changed_note(&self, who: &str, key: &str) -> gtk::Box {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let text = super::label(
            &tf("crypto.keyChange.note", &[("address", &who)]),
            &["caption", "warning"],
        );
        text.set_wrap(true);
        text.set_ellipsize(gtk::pango::EllipsizeMode::None);
        text.set_hexpand(true);
        line.append(&text);
        let verify = gtk::Button::builder()
            .label(t("crypto.verifyKey"))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let (w, who, key) = (self.w.clone(), who.to_string(), key.to_string());
        let account = (self.route)().account;
        verify.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.verify_key(&who, &who, &key, &account);
            }
        });
        line.append(&verify);
        line
    }

    fn pressed(self: &Rc<Self>) {
        let press = self.state.borrow().press();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let Some(w) = this.w.upgrade() else { return };
            match press {
                Press::Nothing => {
                    let title = this.state.borrow().title();
                    w.say(&title);
                    return;
                }
                Press::LookUp => {
                    let missing = {
                        let mut state = this.state.borrow_mut();
                        state.looked = true;
                        state.keys.clone().unwrap_or_default().missing
                    };
                    w.look_up_keys(&missing);
                    this.show();
                    return;
                }
                Press::On => {
                    let mut state = this.state.borrow_mut();
                    state.secrecy.on = true;
                    state.secrecy.user_off = false;
                    this.chosen.set(true);
                }
                Press::Off | Press::Ask(_) => {
                    if let Press::Ask(why) = press
                        && !ask::confirm(
                            &w.front(),
                            t("crypto.toggle.offTitle"),
                            why,
                            t("crypto.toggle.offConfirm"),
                            true,
                        )
                        .await
                    {
                        return;
                    }
                    let mut state = this.state.borrow_mut();
                    state.secrecy.on = false;
                    state.secrecy.user_off = true;
                    this.chosen.set(true);
                }
            }
            this.show();
            this.tell(false);
        });
    }

    /// How the message goes out, and whose keys changed, unless something
    /// holds it up.
    fn settled(
        &self,
        was_on: bool,
        asked: Result<(), String>,
    ) -> Result<(Secrecy, Vec<String>), String> {
        let state = self.state.borrow();
        let keys = state.keys.clone().unwrap_or_default();
        if was_on && !state.secrecy.on {
            // Shown locked as Send was pressed: it doesn't go out open. The
            // lock shows so now, for the next try.
            let why = if keys.missing.is_empty() {
                t("crypto.toggle.accountOff")
                    .trim_end_matches(['.', '。'])
                    .to_string()
            } else {
                no_key(&keys.missing)
            };
            return Err(format!("{why}. {}", t("crypto.sendAgain")));
        }
        if let Some(why) = state.held_up() {
            return Err(match asked {
                Err(err) => format!("{why}: {err}"),
                Ok(()) => why,
            });
        }
        let changed = keys.changed.into_iter().map(|(who, _)| who).collect();
        Ok((state.secrecy.clone(), changed))
    }

    /// Whether the message may go out as it is, by the keys as they are now.
    /// An empty error when the user would rather not.
    pub async fn ready(self: &Rc<Self>) -> Result<Secrecy, String> {
        let was_on = self.state.borrow().secrecy.on;
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        // Overtaken, its answer isn't in yet: the message waits for one that is.
        let asked = loop {
            if let Some(asked) = self.ask_keys().await {
                break asked;
            }
        };
        let (secrecy, changed) = self.settled(was_on, asked)?;
        if secrecy.on
            && !changed.is_empty()
            && let Some(w) = self.w.upgrade()
        {
            let body = tf(
                "crypto.keyChange.confirmMessage",
                &[("addresses", &changed.join(", "))],
            );
            if !ask::confirm(
                &w.front(),
                t("crypto.keyChange.confirmTitle"),
                &body,
                t("crypto.keyChange.sendAnyway"),
                true,
            )
            .await
            {
                return Err(String::new());
            }
        }
        Ok(secrecy)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(missing: &[&str]) -> Option<Keys> {
        Some(Keys {
            enabled: true,
            missing: missing.iter().map(|who| who.to_string()).collect(),
            ..Keys::default()
        })
    }

    fn state(guard: Guard, on: bool, keys: Option<Keys>) -> State {
        State {
            secrecy: Secrecy {
                guard,
                on,
                ..Secrecy::default()
            },
            keys,
            looked: false,
        }
    }

    #[test]
    fn new_mail_is_locked_when_everyone_has_a_key() {
        let mut new = state(Guard::Nothing, false, keys(&[]));
        new.settle(true, false);
        assert!(!new.secrecy.on, "nobody to encrypt to yet");
        new.settle(true, true);
        assert!(new.secrecy.on);
        new.keys = keys(&["bob@example.org"]);
        new.settle(true, true);
        assert!(!new.secrecy.on, "someone has none");
        new.keys = keys(&[]);
        new.settle(false, true);
        assert!(!new.secrecy.on, "not wanted by itself");
        new.secrecy.user_off = true;
        new.settle(true, true);
        assert!(!new.secrecy.on, "taken off stays off");
    }

    #[test]
    fn decrypted_text_never_loses_its_lock_by_itself() {
        for guard in [Guard::Reply, Guard::Forward, Guard::Copied, Guard::Draft] {
            let mut held = state(guard, true, keys(&["bob@example.org"]));
            held.settle(true, true);
            assert!(held.secrecy.on, "{guard:?}");
            assert!(held.held_up().is_some(), "{guard:?}");
            assert_eq!(held.press(), Press::LookUp, "{guard:?}");
        }
    }

    #[test]
    fn an_account_that_cant_encrypt_only_answers() {
        let off = || Some(Keys::default());
        let mut reply = state(Guard::Reply, true, off());
        reply.settle(true, true);
        assert!(!reply.secrecy.on);
        let mut params = json!({});
        reply.secrecy.add_to(&mut params);
        assert_eq!(params, json!({ "plain": true }));
        // From one that can again, it is locked again, key or no key.
        reply.keys = keys(&["bob@example.org"]);
        reply.settle(false, true);
        assert!(reply.secrecy.on && reply.held_up().is_some());
        reply.secrecy.on = false;
        reply.secrecy.user_off = true;
        reply.settle(false, true);
        assert!(!reply.secrecy.on, "the user took it off");
        for guard in [Guard::Forward, Guard::Copied, Guard::Draft] {
            let mut held = state(guard, true, off());
            held.settle(true, true);
            assert!(held.secrecy.on && held.held_up().is_some(), "{guard:?}");
        }
    }

    #[test]
    fn decrypted_text_is_never_sent_open() {
        for guard in [Guard::Forward, Guard::Copied] {
            assert_eq!(state(guard, true, keys(&[])).press(), Press::Nothing);
            let mut params = json!({});
            Secrecy {
                guard,
                ..Secrecy::default()
            }
            .add_to(&mut params);
            assert_eq!(params, json!({ "encrypt": true }), "{guard:?}");
        }
    }

    #[test]
    fn unlocking_an_answer_asks_first() {
        assert!(matches!(
            state(Guard::Reply, true, keys(&[])).press(),
            Press::Ask(_)
        ));
        assert_eq!(state(Guard::Nothing, true, keys(&[])).press(), Press::Off);
        assert_eq!(state(Guard::Nothing, false, keys(&[])).press(), Press::On);
    }

    #[test]
    fn keys_not_checked_hold_up_what_is_locked() {
        assert!(state(Guard::Reply, true, None).held_up().is_some());
        assert!(state(Guard::Nothing, false, None).held_up().is_none());
    }

    #[test]
    fn what_the_core_hears() {
        let mut params = json!({});
        Secrecy::default().add_to(&mut params);
        assert_eq!(params, json!({}), "the core decides");
        Secrecy {
            user_off: true,
            sign: Some(false),
            ..Secrecy::default()
        }
        .add_to(&mut params);
        assert_eq!(params, json!({ "plain": true, "sign": false }));
    }

    #[test]
    fn everyone_in_every_field_counts_once() {
        let route = Route {
            to: vec![
                "Bob <Bob@example.org>, carol@example.org".into(),
                "\"Lane, Ann\" <ann@example.org>".into(),
                "bob@example.org, dav".into(),
            ],
            ..Route::default()
        };
        assert_eq!(
            route.addresses(),
            ["bob@example.org", "carol@example.org", "ann@example.org"]
        );
    }
}
