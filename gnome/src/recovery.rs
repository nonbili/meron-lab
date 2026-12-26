//! Starting the core again when it dies by itself, as Meron does. Each try in
//! a row waits longer; after the last the user is asked.

use super::Window;
use super::startup::Startup;
use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const WAITS: [u64; 5] = [1, 2, 5, 15, 30];
/// How long a core has to run for its next end to count as the first.
const STEADY: Duration = Duration::from_secs(2 * 60);

#[derive(Default)]
pub struct Recovery {
    tries: Cell<usize>,
    started: Cell<Option<Instant>>,
    /// From its end until it is ready again.
    down: Cell<bool>,
    /// It ran but couldn't open the mail, and said why: another start would
    /// end the same.
    hopeless: Cell<bool>,
}

impl Recovery {
    pub fn gave_up(&self) {
        self.hopeless.set(true);
    }

    /// Whether the core that is ready now is one started again.
    pub fn over(&self) -> bool {
        self.hopeless.set(false);
        self.down.replace(false)
    }

    /// How long to wait before the next try, unless there were enough.
    fn next(&self, now: Instant) -> Option<Duration> {
        let ran = self.started.get().map(|at| now.duration_since(at));
        if ran.is_some_and(|ran| ran >= STEADY) {
            self.tries.set(0);
        }
        let tries = self.tries.get();
        self.tries.set(tries + 1);
        WAITS.get(tries).copied().map(Duration::from_secs)
    }
}

impl Window {
    /// The core is gone.
    pub fn core_stopped(self: &Rc<Self>, startup: &Rc<Startup>) {
        if self.leaving.get() || self.recovery.hopeless.get() {
            return;
        }
        let Some(wait) = self.recovery.next(Instant::now()) else {
            let (w, page) = (Rc::downgrade(self), Rc::downgrade(startup));
            startup.stopped(move || {
                if let (Some(w), Some(page)) = (w.upgrade(), page.upgrade()) {
                    w.recovery.tries.set(0);
                    page.show_app();
                    w.start_core_again(&page);
                }
            });
            // Closed, the app may be running with no window.
            self.window.present();
            return;
        };
        if !self.recovery.down.replace(true) {
            self.say("Meron’s mail engine stopped. Starting it again…");
        }
        let (w, startup) = (Rc::downgrade(self), startup.clone());
        glib::timeout_add_local_once(wait, move || {
            if let Some(w) = w.upgrade().filter(|w| !w.leaving.get()) {
                w.start_core_again(&startup);
            }
        });
    }

    fn start_core_again(self: &Rc<Self>, startup: &Rc<Startup>) {
        self.recovery.started.set(Some(Instant::now()));
        if let Err(err) = self.core.restart() {
            eprintln!("meron-gnome: cannot start the core again: {err}");
            self.core_stopped(startup);
        }
    }

    /// A core started again knows nothing of what was asked of the last one,
    /// and what was asked meanwhile failed.
    pub fn core_recovered(self: &Rc<Self>) {
        self.board.forget_watches();
        self.clone().load_accounts();
        self.say("The mail engine is running again");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_try_in_a_row_waits_longer() {
        let recovery = Recovery::default();
        let now = Instant::now();
        recovery.started.set(Some(now));
        let waits: Vec<u64> = std::iter::from_fn(|| recovery.next(now))
            .map(|wait| wait.as_secs())
            .collect();
        assert_eq!(waits, WAITS);
        assert_eq!(recovery.next(now), None);
        // It ran for a while: a fresh start.
        assert_eq!(recovery.next(now + STEADY), Some(Duration::from_secs(1)));
    }
}
