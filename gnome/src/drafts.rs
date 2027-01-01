//! Keeping what is being written: a message in the editor, or a quick reply,
//! is saved to the account's Drafts a moment after the last change, and again
//! before its tab, its conversation or the window goes. Each has a [`Keeper`],
//! which knows its copy in Drafts and works on it one step at a time, so a
//! save never crosses a send or a discard.

use super::compose::{Draft, Opening};
use super::core::Core;
use super::i18n::{because, t};
use super::lock::{Guard, Secrecy};
use super::{Window, ask, str_of};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// How long writing has to pause before it is saved.
const PAUSE: Duration = Duration::from_secs(2);
/// The same for a message with large files, as each save uploads them again.
const PAUSE_LARGE: Duration = Duration::from_secs(20);
const LARGE: u64 = 2 * 1024 * 1024;
/// How long until one that failed is tried again.
const AGAIN: Duration = Duration::from_secs(60);

/// A message as it is written now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Written {
    pub draft: Draft,
    /// Nothing in it worth keeping.
    pub blank: bool,
}

/// What a save came to, for whoever shows it.
pub enum Saved {
    Kept,
    /// It was emptied, and its copy went.
    Dropped,
    Failed(String),
}

/// A draft's copy on the server: the account it is in, and its Message-ID.
#[derive(Clone, Debug, PartialEq)]
struct Copy {
    account: String,
    id: String,
}

type Read = Box<dyn Fn() -> Written>;
type Told = Box<dyn Fn(Saved)>;

/// How long after a change it is kept on this computer.
const NOTED: Duration = Duration::from_millis(500);

pub struct Keeper {
    core: Rc<Core>,
    /// Its name among what isn't in Drafts yet (see `unsent`).
    name: String,
    noting: RefCell<Option<glib::SourceId>>,
    /// The message's copy in Drafts, once it has one.
    copy: RefCell<Option<Copy>>,
    /// Copies it left in other accounts' Drafts as its sender changed, to be
    /// taken out once the new one is saved.
    left: RefCell<Vec<Copy>>,
    /// What the copy holds; before there is one, what the message began with.
    kept: RefCell<Option<Draft>>,
    /// Whether it was saved from here.
    saved: Cell<bool>,
    /// Reads the message from its fields.
    read: RefCell<Option<Read>>,
    /// Told what each save came to.
    told: RefCell<Option<Told>>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Sent or thrown away: never saved again.
    ended: Cell<bool>,
    /// It went out, as far as is known: only the server's word is missing.
    unconfirmed: Cell<bool>,
    /// Its account is gone, and the user hasn't said which other it goes out
    /// from: until then it isn't put in another's Drafts by itself.
    held: Cell<bool>,
    /// Copies of a reopened draft's files, removed as this closes.
    files: RefCell<Vec<PathBuf>>,
    /// Holds one token while a save, a send or a discard goes on.
    turn: (async_channel::Sender<()>, async_channel::Receiver<()>),
}

/// Held for as long as something works on the draft's copy.
pub struct Turn(async_channel::Receiver<()>);

impl Drop for Turn {
    fn drop(&mut self) {
        let _ = self.0.try_recv();
    }
}

impl Keeper {
    pub fn new(core: &Rc<Core>) -> Rc<Keeper> {
        Keeper::named(core, &glib::uuid_string_random())
    }

    fn named(core: &Rc<Core>, name: &str) -> Rc<Keeper> {
        Rc::new(Keeper {
            core: core.clone(),
            name: name.to_string(),
            noting: RefCell::default(),
            copy: RefCell::default(),
            left: RefCell::default(),
            kept: RefCell::default(),
            saved: Cell::new(false),
            read: RefCell::default(),
            told: RefCell::default(),
            timer: RefCell::default(),
            ended: Cell::new(false),
            unconfirmed: Cell::new(false),
            held: Cell::new(false),
            files: RefCell::default(),
            turn: async_channel::bounded(1),
        })
    }

    /// The keeper of a draft already in `account`'s Drafts.
    pub fn of(core: &Rc<Core>, account: &str, id: &str) -> Rc<Keeper> {
        let keeper = Keeper::new(core);
        let unconfirmed = core.unsent.is_unconfirmed(core, account, id);
        keeper.unconfirmed.set(unconfirmed);
        keeper.copy.replace(Some(Copy {
            account: account.to_string(),
            id: id.to_string(),
        }));
        keeper
    }

    /// The keeper of a message an earlier run could not save, as `entry` told
    /// of it under `name`.
    pub fn again(core: &Rc<Core>, name: &str, entry: &Value) -> Rc<Keeper> {
        let copy = &entry["copy"];
        let keeper = Keeper::named(core, name);
        keeper.held.set(entry["held"] == true);
        keeper.unconfirmed.set(entry["unconfirmed"] == true);
        let read = |copy: &Value| Copy {
            account: str_of(copy, "account"),
            id: str_of(copy, "id"),
        };
        if copy.is_object() {
            keeper.copy.replace(Some(read(copy)));
        }
        let left = entry["left"].as_array().into_iter().flatten();
        keeper.left.replace(left.map(read).collect());
        // Whatever it says is news to Drafts.
        keeper.kept.replace(Some(Draft::default()));
        keeper
    }

    /// Keep it on this computer for as long as Drafts doesn't have it.
    pub fn note(&self) {
        if let Some(source) = self.noting.take() {
            source.remove();
        }
        self.core.unsent.keep(&self.core, &self.name, self.entry());
        // Drafts has no place for this.
        if self.unconfirmed.get()
            && !self.ended.get()
            && let Some(copy) = self.copy.borrow().as_ref()
        {
            let unsent = &self.core.unsent;
            unsent.set_unconfirmed(&self.core, &copy.account, &copy.id, true);
        }
    }

    /// Bring what is kept here up to date now, if that was to come.
    fn note_now(&self) {
        if self.noting.borrow().is_some() {
            self.note();
        }
    }

    /// What `again` takes to go on with it; none when Drafts has it all.
    fn entry(&self) -> Option<Value> {
        let written = self.written().filter(|written| {
            !written.blank && Some(&written.draft) != self.kept.borrow().as_ref()
        })?;
        let told = |copy: &Copy| json!({ "account": copy.account, "id": copy.id });
        let copy = self.copy.borrow().as_ref().map(told);
        let left: Vec<Value> = self.left.borrow().iter().map(told).collect();
        Some(json!({
            "server": super::unsent::place(&self.core),
            "copy": copy,
            "left": left,
            "held": self.held.get(),
            "unconfirmed": self.unconfirmed.get(),
            "draft": super::unsent::write_draft(&written.draft),
        }))
    }

    /// Whether the user has yet to choose whom it goes out from.
    pub fn is_held(&self) -> bool {
        self.held.get()
    }

    /// The user chose whom it goes out from.
    pub fn release(&self) {
        self.held.set(false);
    }

    /// Remove these copies of the draft's files once it is let go.
    pub fn owns_files(&self, files: Vec<PathBuf>) {
        self.files.replace(files);
    }

    /// Whether a send of it may have gone through. Kept here, as the message
    /// goes on from a quick reply to the editor.
    pub fn may_have_gone(&self) -> bool {
        self.unconfirmed.get()
    }

    /// Note why a send of it failed. Once it may have gone, it stays so.
    pub fn failed_to_go(&self, err: &str) {
        if crate::compose::is_unconfirmed(err) {
            self.unconfirmed.set(true);
            // A next start has to know as well.
            self.note();
        }
    }

    /// Follow the message `read` gives. A message never saved counts as
    /// unchanged for as long as it is as it is now.
    pub fn follow(&self, read: impl Fn() -> Written + 'static, told: impl Fn(Saved) + 'static) {
        self.kept.borrow_mut().get_or_insert_with(|| read().draft);
        self.read.replace(Some(Box::new(read)));
        self.told.replace(Some(Box::new(told)));
    }

    /// The message leaves where it was written, as `draft`: that is what is
    /// kept until it is sent, also when what it was written in closed.
    pub fn hold_as(&self, draft: Draft, told: impl Fn(Saved) + 'static) {
        self.stop_timer();
        self.ended.set(false);
        let read = move || Written {
            draft: draft.clone(),
            blank: false,
        };
        self.follow(read, told);
        self.note();
    }

    /// Whether this keeps the draft with Message-ID `id`.
    pub fn holds(&self, id: &str) -> bool {
        !self.ended.get()
            && self
                .copy
                .borrow()
                .as_ref()
                .is_some_and(|copy| same_id(&copy.id, id))
    }

    /// The Message-ID of its copy in Drafts; none without one.
    pub fn copy_id(&self) -> String {
        let copy = self.copy.borrow();
        copy.as_ref()
            .map(|copy| copy.id.clone())
            .unwrap_or_default()
    }

    /// Whether Drafts has a copy of it.
    pub fn has_copy(&self) -> bool {
        self.copy.borrow().is_some()
    }

    /// The message as it is now, unless it is sent or thrown away.
    pub fn written(&self) -> Option<Written> {
        if self.ended.get() {
            return None;
        }
        self.read.borrow().as_ref().map(|read| read())
    }

    /// Whether the message differs from what is kept of it.
    pub fn is_unsaved(&self) -> bool {
        self.written()
            .is_some_and(|written| Some(&written.draft) != self.kept.borrow().as_ref())
    }

    /// The lock changed by itself: a message still as it was opened goes on as
    /// unchanged. Not one saved from here, whose copy may need encrypting now.
    /// Whether it does.
    pub fn take_lock(&self) -> bool {
        let Some(written) = self.written().filter(|_| !self.saved.get()) else {
            return false;
        };
        let mut kept = self.kept.borrow_mut();
        let same = kept.as_ref().is_some_and(|kept| {
            let secrecy = written.draft.secrecy.clone();
            written.draft
                == Draft {
                    secrecy,
                    ..kept.clone()
                }
        });
        if same {
            kept.replace(written.draft);
        }
        same
    }

    /// Whether throwing the message away loses anything written: a copy in
    /// Drafts, or changes not saved yet.
    pub fn is_worth_asking(&self) -> bool {
        self.written().is_some_and(|written| !written.blank)
            && (self.copy.borrow().is_some() || self.is_unsaved())
    }

    /// Whether a save, a send or a discard goes on.
    pub fn is_busy(&self) -> bool {
        self.turn.1.is_full()
    }

    /// Wait for what goes on with the copy, and hold off what comes next.
    pub async fn turn(&self) -> Turn {
        let _ = self.turn.0.send(()).await;
        Turn(self.turn.1.clone())
    }

    /// The message changed: save it once the writing pauses.
    pub fn changed(self: &Rc<Self>) {
        self.stop_timer();
        let Some(written) = self.written() else {
            return;
        };
        let files: u64 = written.draft.attachments.iter().map(|f| f.size).sum();
        let pause = if files > LARGE { PAUSE_LARGE } else { PAUSE };
        if !self.held.get() {
            self.keep_in(pause);
        }
        if self.noting.borrow().is_none() {
            let this = Rc::downgrade(self);
            let source = glib::timeout_add_local_once(NOTED, move || {
                if let Some(this) = this.upgrade() {
                    this.noting.take();
                    this.note();
                }
            });
            self.noting.replace(Some(source));
        }
    }

    fn keep_in(self: &Rc<Self>, pause: Duration) {
        self.stop_timer();
        let this = Rc::downgrade(self);
        let source = glib::timeout_add_local_once(pause, move || {
            let Some(this) = this.upgrade() else { return };
            // Fired, so there is nothing left to remove.
            this.timer.take();
            glib::spawn_future_local(async move {
                // The server may be back by then. Unless a change, or the
                // end of it, came while this was tried.
                if this.keep().await.is_err() && this.timer.borrow().is_none() && !this.ended.get()
                {
                    this.keep_in(AGAIN);
                }
            });
        });
        self.timer.replace(Some(source));
    }

    fn stop_timer(&self) {
        if let Some(source) = self.timer.take() {
            source.remove();
        }
    }

    /// Save the message if it changed since it was last saved. Whether there
    /// was something to save.
    pub async fn keep(&self) -> Result<bool, String> {
        let _turn = self.turn().await;
        self.stop_timer();
        let Some(written) = self.written() else {
            return Ok(false);
        };
        if Some(&written.draft) == self.kept.borrow().as_ref() {
            return Ok(false);
        }
        if self.held.get() {
            // It is nowhere but here.
            self.note();
            return self.core.unsent.try_write(&self.core).await.map(|()| false);
        }
        let blank = written.blank;
        let result = self.write(written).await;
        self.note();
        if let Some(told) = self.told.borrow().as_ref() {
            told(match &result {
                Ok(()) if blank => Saved::Dropped,
                Ok(()) => Saved::Kept,
                Err(err) => Saved::Failed(err.clone()),
            });
        }
        result.map(|()| !blank)
    }

    // feature: compose.drafts
    async fn write(&self, written: Written) -> Result<(), String> {
        let Written { draft, blank } = written;
        if blank {
            self.drop_copies().await?;
            self.kept.replace(Some(draft));
            return Ok(());
        }
        // A draft lives in the Drafts of the account it goes out from.
        if self
            .copy
            .borrow()
            .as_ref()
            .is_some_and(|copy| copy.account != draft.account)
        {
            self.left.borrow_mut().extend(self.copy.take());
        }
        let known = self.copy.borrow().as_ref().map(|copy| copy.id.clone());
        let id = match known {
            Some(id) => id,
            None => {
                let params = json!({ "account_id": draft.account, "draft": true });
                let id = self.core.call("mail.allocateIdentity", params).await?;
                let id = str_of(&id, "message_id");
                // Known before the save: one that fails may have been written
                // all the same, and the next replaces it.
                self.copy.replace(Some(Copy {
                    account: draft.account.clone(),
                    id: id.clone(),
                }));
                // Also by the next start, should this one end meanwhile.
                self.note();
                id
            }
        };
        let mut params = draft.send_params();
        params["draft_id"] = json!(id);
        self.saved.set(true);
        self.core.call("save_draft", params).await?;
        self.kept.replace(Some(draft));
        // The message is safe: a copy left behind elsewhere is no reason to
        // say it isn't. It is tried again with the next save.
        if let Err(err) = self.drop_left().await {
            eprintln!("meron-gnome: a draft's old copy is still there: {err}");
        }
        Ok(())
    }

    /// Take the message's copies out of Drafts.
    async fn drop_copies(&self) -> Result<(), String> {
        self.left.borrow_mut().extend(self.copy.take());
        self.drop_left().await
    }

    async fn drop_left(&self) -> Result<(), String> {
        loop {
            let Some(copy) = self.left.borrow().last().cloned() else {
                return Ok(());
            };
            let params = json!({ "account": copy.account, "draft_id": copy.id });
            self.core.call("discard_draft", params).await?;
            let unsent = &self.core.unsent;
            unsent.set_unconfirmed(&self.core, &copy.account, &copy.id, false);
            self.left.borrow_mut().retain(|left| *left != copy);
        }
    }

    /// The message went out, or is thrown away: take it out of Drafts and
    /// never save it again. For whoever holds the turn already.
    pub async fn end(&self, _turn: &Turn) -> Result<(), String> {
        self.release();
        self.close();
        self.drop_copies().await
    }

    /// Stop keeping the message, its copy staying as it is.
    pub fn close(&self) {
        // Nowhere but here, it opens again at the next start.
        let stays = self.held.get();
        if stays {
            self.note();
        }
        self.ended.set(true);
        self.stop_timer();
        if stays {
            self.files.take();
        } else {
            self.note();
        }
        // These hold the fields, which hold this.
        self.read.take();
        self.told.take();
        self.drop_files();
    }

    fn drop_files(&self) {
        // The next start opens it again, with these.
        if self.core.unsent.is_left(&self.name) {
            return;
        }
        // Each is alone in a folder of its own.
        for dir in self.files.take().iter().filter_map(|file| file.parent()) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.drop_files();
    }
}

/// Message-IDs name the same message with or without their brackets.
pub fn same_id(one: &str, other: &str) -> bool {
    let bare = |id: &str| {
        id.trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .to_lowercase()
    };
    !bare(one).is_empty() && bare(one) == bare(other)
}

/// Something being written in the window. A quick reply starts over with a
/// new keeper once it is sent or moved to the editor, hence the slot.
#[derive(Clone)]
pub struct Writing {
    /// The widget it is written in.
    pub place: glib::WeakRef<gtk::Widget>,
    pub keeper: Rc<RefCell<Rc<Keeper>>>,
    /// Files still being looked at, which it mustn't be saved without.
    pub pending: Rc<dyn Fn() -> bool>,
}

impl Writing {
    fn keeper(&self) -> Rc<Keeper> {
        self.keeper.borrow().clone()
    }

    fn needs_care(&self) -> bool {
        (self.pending)() || self.keeper().is_busy() || self.keeper().is_unsaved()
    }

    /// Save it once nothing goes on with it: a send under way comes first,
    /// and leaves nothing to save unless it fails.
    async fn settle(&self) -> Result<bool, String> {
        while (self.pending)() {
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        self.keeper().keep().await
    }
}

impl Window {
    /// Look after something being written until it is let go.
    pub fn look_after(&self, writing: Writing) {
        self.writings.borrow_mut().push(writing);
    }

    fn writings_in(&self, widget: &gtk::Widget) -> Vec<Writing> {
        self.writings
            .borrow()
            .iter()
            .filter(|writing| {
                writing
                    .place
                    .upgrade()
                    .is_some_and(|place| place == *widget || place.is_ancestor(widget))
            })
            .cloned()
            .collect()
    }

    /// Where open conversations show the draft `keeper` holds, to take it out
    /// of them once it is sent or discarded.
    pub fn bubbles_of(&self, keeper: &Keeper) -> Vec<gtk::Box> {
        let mut shown = self.draft_bubbles.borrow_mut();
        shown.retain(|(_, bubble)| bubble.upgrade().is_some());
        shown
            .iter()
            .filter(|(id, _)| keeper.holds(id))
            .filter_map(|(_, bubble)| bubble.upgrade())
            .collect()
    }

    /// Whether anything written would go out from `account`, or is kept in
    /// its Drafts.
    pub fn writes_from(&self, account: &str) -> bool {
        self.writings.borrow().iter().any(|writing| {
            let keeper = writing.keeper();
            keeper.is_busy()
                || keeper
                    .written()
                    .is_some_and(|written| written.draft.account == account && !written.blank)
        })
    }

    /// Look after these no longer.
    pub fn forget(&self, gone: &[Writing]) {
        for writing in gone {
            writing.keeper().close();
        }
        self.writings
            .borrow_mut()
            .retain(|writing| !gone.iter().any(|w| Rc::ptr_eq(&w.keeper, &writing.keeper)));
    }

    /// A tab is closing. Returns whether it can go at once; otherwise it goes
    /// once what is written in it is saved, or stays if the user would
    /// rather keep it.
    pub fn may_close(self: &Rc<Self>, page: &adw::TabPage) -> bool {
        let writings = self.writings_in(&page.child());
        if !writings.iter().any(Writing::needs_care) {
            self.forget(&writings);
            return true;
        }
        // A conversation picked meanwhile opens in a tab of its own, not in
        // this one as it goes. Kept after all, it stays as an ordinary tab.
        if self.preview.page().as_ref() == Some(page) {
            self.keep_current();
            self.drop_pick();
            self.thread_list.unselect_all();
        }
        let (w, page) = (self.clone(), page.clone());
        page.child().set_sensitive(false);
        page.set_loading(true);
        glib::spawn_future_local(async move {
            let go = match settle_all(&writings).await {
                Ok(kept) => {
                    if kept {
                        w.toasts
                            .add_toast(adw::Toast::new(t("composer.status.savedToDrafts")));
                        w.clone().mail_changed();
                    }
                    true
                }
                Err(err) => {
                    w.lose_drafts(
                        &w.window,
                        t("contacts.notesUnsaved"),
                        &err,
                        t("buttons.discard"),
                    )
                    .await
                }
            };
            if go {
                w.forget(&writings);
            } else {
                page.child().set_sensitive(true);
                page.set_loading(false);
            }
            w.tabs.close_page_finish(&page, go);
        });
        false
    }

    /// The same for a window beside the main one, showing `content`.
    pub fn may_close_beside(self: &Rc<Self>, window: &adw::Window, content: &gtk::Widget) -> bool {
        let writings = self.writings_in(content);
        // Leaving, everything is saved already, or given up.
        if self.leaving.get() || !writings.iter().any(Writing::needs_care) {
            self.forget(&writings);
            return true;
        }
        // Closed again while it saves.
        if !content.get_sensitive() {
            return false;
        }
        content.set_sensitive(false);
        let (w, window, content) = (self.clone(), window.clone(), content.clone());
        glib::spawn_future_local(async move {
            let go = match settle_all(&writings).await {
                Ok(kept) => {
                    if kept {
                        w.toasts
                            .add_toast(adw::Toast::new(t("composer.status.savedToDrafts")));
                        w.clone().mail_changed();
                    }
                    true
                }
                Err(err) => {
                    window.present();
                    w.lose_drafts(
                        &window,
                        t("contacts.notesUnsaved"),
                        &err,
                        t("buttons.discard"),
                    )
                    .await
                }
            };
            if go {
                w.forget(&writings);
                window.destroy();
            } else {
                content.set_sensitive(true);
            }
        });
        false
    }

    /// Another conversation takes the place of `widget`: save what was being
    /// written there. What can't be saved opens in a tab of its own.
    pub fn leave_writing(self: &Rc<Self>, widget: &gtk::Widget) {
        let writings = self.writings_in(widget);
        if !writings.iter().any(Writing::needs_care) {
            self.forget(&writings);
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            for writing in &writings {
                match writing.settle().await {
                    Ok(false) => {}
                    Ok(true) => {
                        w.toasts
                            .add_toast(adw::Toast::new(t("composer.status.savedToDrafts")));
                        w.clone().mail_changed();
                    }
                    Err(err) => {
                        let keeper = writing.keeper();
                        // Sent meanwhile, it is out of here.
                        let Some(written) = keeper.written().filter(|now| !now.blank) else {
                            continue;
                        };
                        let toast =
                            adw::Toast::new(&because(t("mobile.status.draftSaveFailed"), &err));
                        toast.set_use_markup(false);
                        w.toasts.add_toast(toast);
                        // The editor carries on with the same keeper.
                        if w.compose_from(
                            written.draft,
                            Opening {
                                keeper: Some(keeper.clone()),
                                signed: true,
                                addressed: true,
                                formatted: false,
                            },
                        ) {
                            writing.keeper.replace(Keeper::new(&w.core));
                        } else if let Some(entry) = keeper.entry() {
                            // Its account has to be signed in to first.
                            w.core.unsent.wait(&w.core, entry);
                        }
                    }
                }
            }
            w.forget(&writings);
        });
    }

    /// Go once the core has what was being written in chats, or doesn't take
    /// it: that is a moment's work, so nobody is asked. A message on its way
    /// out may take longer, as its files are copied.
    fn leave_after_chats(self: &Rc<Self>) {
        if self.saving.replace(true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let failed = w.chats.unsendable.get();
            if !w.chats.sending.borrow().is_empty() {
                w.say(t("composer.status.sending"));
            }
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !w.chats.sending.borrow().is_empty() && std::time::Instant::now() < limit {
                glib::timeout_future(std::time::Duration::from_millis(50)).await;
            }
            let stuck = !w.chats.sending.borrow().is_empty();
            // What went wrong was said, and is to be read first.
            let mut go = w.chats.unsendable.get() == failed;
            if stuck || !go {
                // Quitting from the background, there is no window to say it in.
                w.window.present();
            }
            if stuck {
                let body = t("gnome.quit.chatSending");
                go = ask::confirm(
                    &w.window,
                    t("gnome.quit.whileSending"),
                    body,
                    t("store.newer.quit"),
                    true,
                )
                .await;
            }
            if !go {
                w.saving.set(false);
                w.stay();
                return;
            }
            // Sent, a message is no draft any more, which is saved too.
            for _ in 0..40 {
                if !w.chats.saving.get() {
                    break;
                }
                glib::timeout_future(std::time::Duration::from_millis(50)).await;
            }
            // Those that still wait won't be taken. Drafts of mail may yet keep
            // the window, and the message may go out after all then.
            w.chats.saving.set(false);
            w.saving.set(false);
            w.chats.given_up.set(true);
            if w.may_quit() {
                w.leave();
            }
            w.chats.given_up.set(false);
        });
    }

    /// Something is typed in a form or a note, which only the user can save:
    /// ask whether it may go, and quit if so.
    fn ask_then_leave(self: &Rc<Self>) {
        if self.saving.replace(true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            // Quitting from the background, there is no window to ask in.
            w.window.present();
            let sure = crate::forms::sure_to_lose(&w.window).await;
            w.saving.set(false);
            if sure {
                w.may_lose_typed.set(true);
                w.quit();
            } else {
                w.stay();
            }
        });
    }

    /// Quit once the changed tasks are saved.
    fn leave_after_tasks(self: &Rc<Self>) {
        if self.saving.replace(true) {
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move {
            let failed = w.panels.unsaved_tasks.get();
            let limit = std::time::Duration::from_secs(10);
            let saved = glib::future_with_timeout(limit, w.tasks_saved()).await;
            w.saving.set(false);
            if saved.is_ok() && w.panels.unsaved_tasks.get() == failed {
                w.quit();
            } else {
                // What went wrong was said, and is to be read first.
                w.window.present();
                w.stay();
            }
        });
    }

    async fn tasks_saved(&self) {
        while self.panels.saving_tasks.get() > 0 {
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
    }

    /// The window is closing. Returns whether it can go at once; otherwise it
    /// closes again once everything written is saved.
    pub fn may_quit(self: &Rc<Self>) -> bool {
        if !self.leaving.get() {
            if !self.may_lose_typed.get()
                && (crate::forms::any_changed() || self.has_unsaved_note())
            {
                self.ask_then_leave();
                return false;
            }
            self.finish_task("");
            if self.panels.saving_tasks.get() > 0 {
                self.leave_after_tasks();
                return false;
            }
        }
        if !self.leaving.get() && self.flush_chat_drafts() {
            self.leave_after_chats();
            return false;
        }
        let writings = self.writings.borrow().clone();
        // What was written and taken back again mustn't be there next time.
        writings.iter().for_each(|w| w.keeper().note_now());
        let sending = self.sends.get() > 0;
        let writing =
            sending || writings.iter().any(Writing::needs_care) || self.core.unsent.is_writing();
        if self.leaving.get() || (!writing && !self.reactions.held()) {
            return true;
        }
        if self.saving.replace(true) {
            return false;
        }
        self.toasts
            .add_toast(adw::Toast::new(if writing && !sending {
                t("composer.status.savingDraft")
            } else {
                t("composer.status.sending")
            }));
        // Nothing more is written while it saves.
        let held = self.toasts.child();
        if let Some(held) = &held {
            held.set_sensitive(false);
        }
        self.beside.set_sensitive(false);
        let w = self.clone();
        glib::spawn_future_local(async move {
            // One that didn't go out says why, which is to be read first.
            let kept = w.sends_kept.get();
            let reacted = w.settle_reactions().await;
            // One may still ask something, or look for keys.
            while w.sends.get() > 0 {
                glib::timeout_future(Duration::from_millis(50)).await;
            }
            let sent = w.sends_kept.get() == kept;
            if !sent {
                // Quitting from the background, there is no window to say it in.
                w.window.present();
            }
            let go = match settle_all(&writings).await {
                Ok(_) => reacted && sent,
                Err(err) => {
                    // Quitting from the background, there is no window to ask in.
                    w.window.present();
                    w.lose_drafts(
                        &w.window,
                        t("contacts.notesUnsaved"),
                        &err,
                        t("store.newer.quit"),
                    )
                    .await
                }
            };
            w.saving.set(false);
            if go {
                // Given up, it doesn't come back at the next start.
                w.forget(&writings);
                w.core.unsent.write(&w.core).await;
                w.leave();
                return;
            }
            w.stay();
            w.beside.set_sensitive(true);
            if let Some(held) = held {
                held.set_sensitive(true);
            }
        });
        false
    }

    /// Save everything written, for a session that is ending.
    pub async fn save_everything(self: &Rc<Self>) {
        // On their way while the rest is saved.
        self.flush_chat_drafts();
        self.finish_task("");
        self.save_note().await;
        self.settle_reactions().await;
        let writings = self.writings.borrow().clone();
        // First where nothing is in the way.
        writings.iter().for_each(|writing| writing.keeper().note());
        self.core.unsent.write(&self.core).await;
        let _ = settle_all(&writings).await;
        self.core.unsent.write(&self.core).await;
        self.tasks_saved().await;
        while self.chats.is_busy() {
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
        self.all_left().await;
    }

    /// Something written can't be saved: whether to lose it.
    async fn lose_drafts(
        &self,
        over: &impl IsA<gtk::Widget>,
        title: &str,
        err: &str,
        lose: &str,
    ) -> bool {
        let ask = adw::AlertDialog::new(
            Some(title),
            Some(&format!("{}\n\n{err}", t("gnome.quit.draftNotSaved"))),
        );
        ask.add_responses(&[("keep", t("mobile.compose.keepEditing")), ("lose", lose)]);
        ask.set_response_appearance("lose", adw::ResponseAppearance::Destructive);
        ask.set_default_response(Some("keep"));
        ask.set_close_response("keep");
        ask.choose_future(Some(over)).await == "lose"
    }

    /// Bring forward the editor or quick reply that has the draft `id`.
    pub fn show_writing(self: &Rc<Self>, id: &str) -> bool {
        let place = self
            .writings
            .borrow()
            .iter()
            .filter(|writing| writing.keeper().holds(id))
            .find_map(|writing| writing.place.upgrade());
        let Some(place) = place else {
            return self.show_reply(id);
        };
        let page = (0..self.tabs.n_pages())
            .map(|at| self.tabs.nth_page(at))
            .find(|page| place == page.child() || place.is_ancestor(&page.child()));
        let Some(page) = page else {
            return self.show_beside_with(&place);
        };
        self.tabs.set_selected_page(&page);
        self.reveal_reader();
        true
    }

    /// Wait for the saves of what was closed or left just now, so a draft
    /// read next is the newest.
    pub async fn saves_settled(&self) {
        let writings = self.writings.borrow().clone();
        for writing in writings {
            // On screen still, it is not being let go. A tab being closed is
            // greyed out meanwhile.
            if writing
                .place
                .upgrade()
                .is_some_and(|place| place.root().is_some() && place.is_sensitive())
            {
                continue;
            }
            let keeper = writing.keeper();
            if self.replies.sends(&keeper) {
                continue;
            }
            drop(keeper.turn().await);
        }
    }
}

/// Save each of `writings`; the first error if any fails. Whether any was
/// kept as a draft by this.
async fn settle_all(writings: &[Writing]) -> Result<bool, String> {
    let mut kept = false;
    let mut failed = None;
    for writing in writings {
        match writing.settle().await {
            Ok(saved) => kept |= saved,
            Err(err) => failed = failed.or(Some(err)),
        }
    }
    failed.map_or(Ok(kept), Err)
}

/// A message in Drafts as the editor takes it, but for its files. What the
/// editor has no field for goes along in `extra`, so a save keeps it.
pub fn reopened(message: &Value) -> Draft {
    let mut extra = json!({});
    let forwards = &message["draft_forwards"];
    if forwards.is_object() {
        extra["forwards"] = json!(str_of(forwards, "message_id"));
        extra["forwards_account"] = json!(str_of(forwards, "account"));
    }
    // Saved encrypted, it stays so.
    let mut secrecy = Secrecy::about(Some(message), Guard::Draft);
    secrecy.sign = message["draft_sign"].as_bool();
    // The switch is only kept with encryption turned off.
    secrecy.user_off = secrecy.sign.is_some() && !secrecy.on;
    let references = str_of(message, "references");
    let in_reply_to = match str_of(message, "in_reply_to") {
        parent if parent.trim().is_empty() => references
            .split_whitespace()
            .last()
            .unwrap_or_default()
            .to_string(),
        parent => parent,
    };
    Draft {
        account: str_of(message, "account_id"),
        from: str_of(message, "from_addr"),
        to: str_of(message, "to"),
        cc: str_of(message, "cc"),
        bcc: str_of(message, "bcc"),
        reply_to: str_of(message, "reply_to"),
        subject: str_of(message, "subject"),
        body: str_of(message, "body"),
        in_reply_to,
        references,
        answers: false,
        attachments: Vec::new(),
        secrecy,
        // In its text already.
        quote: String::new(),
        rich: None,
        extra,
    }
}

/// A message as a new one of its own, to change and send: not an answer to it,
/// so it starts a conversation.
pub fn as_new(message: &Value) -> Draft {
    Draft {
        from: String::new(),
        bcc: String::new(),
        reply_to: String::new(),
        in_reply_to: String::new(),
        references: String::new(),
        extra: json!({}),
        secrecy: Secrecy::about(Some(message), Guard::Copied),
        ..reopened(message)
    }
}

/// Whether a draft's HTML says more than its text does.
pub fn has_formatting(html: &str) -> bool {
    let html = html.to_lowercase();
    [
        "<b>", "<b ", "<strong", "<i>", "<i ", "<em", "<u>", "<s>", "<a ", "<img", "<ul", "<ol",
        "<table", "<h1", "<h2", "<h3", "<code", "<pre", "style=\"",
    ]
    .iter()
    .any(|tag| html.contains(tag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_reopens_with_what_the_editor_cant_show() {
        let draft = reopened(&json!({
            "account_id": "ann@example.com",
            "from_addr": "sales@example.com",
            "to": "Bob <bob@example.com>",
            "bcc": "carol@example.com",
            "subject": "Plans",
            "body": "Hello",
            "reply_to": "desk@example.com",
            "references": "<a@example.com> <b@example.com>",
            "crypto": { "encrypted": true },
            "draft_sign": null,
        }));
        assert_eq!(draft.from, "sales@example.com");
        assert_eq!(draft.bcc, "carol@example.com");
        assert_eq!(draft.in_reply_to, "<b@example.com>");
        let params = draft.send_params();
        assert_eq!(params["reply_to"], "desk@example.com");
        assert_eq!(params["encrypt"], true);
        assert!(params.get("plain").is_none());
    }

    #[test]
    fn a_sign_switch_means_encryption_is_off() {
        let draft = reopened(&json!({ "draft_sign": false }));
        let params = draft.send_params();
        assert_eq!(
            (&params["sign"], &params["plain"]),
            (&json!(false), &json!(true))
        );
    }

    #[test]
    fn encrypted_mail_edited_as_new_stays_locked() {
        let new = as_new(&json!({ "body": "Hello", "crypto": { "encrypted": true } }));
        assert_eq!(new.secrecy.guard, Guard::Copied);
        assert!(new.secrecy.on);
        assert_eq!(new.send_params()["encrypt"], true);
        assert_eq!(as_new(&json!({})).secrecy, Secrecy::default());
    }

    #[test]
    fn ids_match_with_or_without_brackets() {
        assert!(same_id("<A@example.com>", "a@example.com"));
        assert!(!same_id("<a@example.com>", "<b@example.com>"));
        assert!(!same_id("", ""));
    }

    #[test]
    fn plain_paragraphs_are_not_formatting() {
        assert!(!has_formatting("<p>Hello</p><p>there<br>Ann</p>"));
        assert!(has_formatting("<p>Hello <strong>there</strong></p>"));
        assert!(has_formatting(
            "<p><a href=\"https://example.com\">x</a></p>"
        ));
    }

    #[test]
    fn a_message_edited_as_new_answers_nothing() {
        let sent = json!({
            "account_id": "a", "from_addr": "me@x.org", "to": "ann@x.org", "cc": "bo@x.org",
            "bcc": "cy@x.org", "subject": "Hi", "body": "Hello", "in_reply_to": "<1@x>",
            "references": "<0@x> <1@x>", "reply_to": "list@x.org",
        });
        let draft = as_new(&sent);
        assert_eq!(
            (draft.to.as_str(), draft.cc.as_str()),
            ("ann@x.org", "bo@x.org")
        );
        assert_eq!(
            (draft.subject.as_str(), draft.body.as_str()),
            ("Hi", "Hello")
        );
        assert!(draft.in_reply_to.is_empty() && draft.references.is_empty());
        assert!(draft.bcc.is_empty() && draft.reply_to.is_empty() && draft.extra == json!({}));
    }
}
