//! The order of the accounts in the strip. Mail accounts keep the one they
//! have everywhere; a setting that every Meron app shares says where accounts
//! of chat services come between them.

use super::views::Rail;
use super::{Window, str_of};
use gtk::glib;
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

pub const ORDER: &str = "sidenav_account_order";

/// Every account in the strip's order: a mail account's place in `saved` goes
/// to whichever mail account is next.
fn ordered(mail: &[String], chats: &[String], saved: &[String]) -> Vec<String> {
    let mut mail_left: VecDeque<&String> = mail.iter().collect();
    let mut chats_left: Vec<&String> = chats.iter().collect();
    let mut order = Vec::new();
    for id in saved {
        if mail.contains(id) {
            order.extend(mail_left.pop_front().cloned());
        } else if let Some(at) = chats_left.iter().position(|chat| *chat == id) {
            order.push(chats_left.remove(at).clone());
        }
    }
    order.extend(mail_left.into_iter().chain(chats_left).cloned());
    order
}

/// The strip's order and that of the mail accounts once `id` has moved past
/// `step` of those shown. Hidden ones stay where they are among the mail
/// accounts, and go right before the next one shown in the strip; but `id` moves
/// even if it is one of them. None at the ends.
fn moved(
    before: &[String],
    mail: &[String],
    hidden: &[String],
    id: &str,
    step: i32,
) -> Option<(Vec<String>, Vec<String>)> {
    let mut visible: Vec<String> = before
        .iter()
        .filter(|one| *one == id || !hidden.contains(one))
        .cloned()
        .collect();
    let from = visible.iter().position(|one| one == id)?;
    let to = usize::try_from(from as i32 + step).ok()?;
    if to >= visible.len() {
        return None;
    }
    visible.swap(from, to);

    let is_mail = |one: &&String| mail.contains(one);
    let mut shown: VecDeque<&String> = visible.iter().filter(is_mail).collect();
    let mail: Vec<String> = mail
        .iter()
        .map(|one| {
            if visible.contains(one) {
                shown.pop_front().unwrap_or(one).clone()
            } else {
                one.clone()
            }
        })
        .collect();

    let mut left: VecDeque<String> = mail.iter().cloned().collect();
    let mut order: Vec<String> = Vec::new();
    for one in &visible {
        if !mail.contains(one) {
            order.push(one.clone());
            continue;
        }
        while let Some(next) = left.pop_front() {
            let there = next == *one;
            order.push(next);
            if there {
                break;
            }
        }
    }
    order.extend(left);
    let placed: HashSet<String> = order.iter().cloned().collect();
    for (at, one) in before.iter().enumerate() {
        if placed.contains(one) {
            continue;
        }
        let next = before[at..].iter().find(|other| placed.contains(*other));
        let to = next.and_then(|next| order.iter().position(|other| other == next));
        order.insert(to.unwrap_or(order.len()), one.clone());
    }
    Some((order, mail))
}

fn ids(accounts: &[Value]) -> Vec<String> {
    accounts
        .iter()
        .map(|account| str_of(account, "id"))
        .collect()
}

impl Window {
    /// The accounts as they stand in the strip, those hidden from it too.
    pub fn rail_accounts(&self) -> Vec<Rail> {
        let (mail, chats) = (self.accounts.borrow(), self.chats.accounts.borrow());
        let find = |all: &[Value], id: &str| {
            let found = all.iter().find(|account| str_of(account, "id") == id);
            found.cloned()
        };
        ordered(&ids(&mail), &ids(&chats), &self.prefs.list(ORDER))
            .iter()
            .filter_map(|id| {
                find(&mail, id)
                    .map(Rail::Account)
                    .or_else(|| find(&chats, id).map(Rail::Chat))
            })
            .collect()
    }

    /// Move an account up or down the strip.
    pub fn move_account(self: &Rc<Self>, id: &str, step: i32) {
        let (mail, chats) = (
            ids(&self.accounts.borrow()),
            ids(&self.chats.accounts.borrow()),
        );
        let before = ordered(&mail, &chats, &self.prefs.list(ORDER));
        let hidden: Vec<String> = before
            .iter()
            .filter(|one| self.prefs.hides(one))
            .cloned()
            .collect();
        let Some((order, now)) = moved(&before, &mail, &hidden, id, step) else {
            return;
        };
        let w = self.clone();
        glib::spawn_future_local(async move {
            if !chats.is_empty() && !w.change_pref(ORDER, json!(order)).await {
                return;
            }
            if now != mail {
                w.set_account("account.reorder", json!({ "accounts": now }))
                    .await;
            }
            w.redraw_strip();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &str) -> Vec<String> {
        names.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn chat_accounts_stand_where_they_were_put() {
        let (mail, chats) = (list("a b c"), list("x y"));
        assert_eq!(ordered(&mail, &chats, &[]), list("a b c x y"));
        assert_eq!(ordered(&mail, &chats, &list("a x b y")), list("a x b y c"));
        // The mail accounts' own order holds, and those gone leave no gap.
        assert_eq!(
            ordered(&mail, &chats, &list("c x gone a")),
            list("a x b c y")
        );
    }

    #[test]
    fn a_mail_account_moves_past_a_chat_account() {
        let before = list("a x b");
        let (order, mail) = moved(&before, &list("a b"), &[], "b", -1).unwrap();
        assert_eq!((order, mail), (list("a b x"), list("a b")));
        let (order, mail) = moved(&before, &list("a b"), &[], "x", -1).unwrap();
        assert_eq!((order, mail), (list("x a b"), list("a b")));
        assert!(moved(&before, &list("a b"), &[], "a", -1).is_none());
        assert!(moved(&before, &list("a b"), &[], "b", 1).is_none());
        assert!(moved(&before, &list("a b"), &[], "gone", 1).is_none());
    }

    #[test]
    fn hidden_accounts_are_moved_past() {
        let (before, mail) = (list("a b c x"), list("a b c"));
        let (order, mail) = moved(&before, &mail, &list("b"), "c", -1).unwrap();
        assert_eq!((order, mail), (list("c b a x"), list("c b a")));
    }

    #[test]
    fn a_hidden_account_moves_too() {
        let (before, mail) = (list("a b x"), list("a b"));
        let (order, mail) = moved(&before, &mail, &list("b"), "b", -1).unwrap();
        assert_eq!((order, mail), (list("b a x"), list("b a")));
    }
}
