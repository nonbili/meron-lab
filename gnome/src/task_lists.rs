//! The task lists behind My Tasks: which one is shown, making, renaming,
//! deleting and clearing them, and putting tasks in another order.

use super::{Window, ask, str_of};
use crate::task_notice::Notice;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::rc::Rc;

/// The list to show: the one picked while it is still there, else the
/// default one.
pub fn shown_list(lists: &Value, picked: &str) -> String {
    let there = lists["lists"]
        .as_array()
        .is_some_and(|all| all.iter().any(|list| str_of(list, "id") == picked));
    if there {
        picked.to_string()
    } else {
        str_of(lists, "default_list_id")
    }
}

/// A list's name in the switcher: one synced with an account says which.
fn list_name(list: &Value) -> String {
    match str_of(list, "account") {
        account if account.is_empty() => str_of(list, "title"),
        account => format!("{} — {account}", str_of(list, "title")),
    }
}

/// `ids` with `moved` put where `target` is. None when nothing moves.
fn moved_to(ids: &[String], moved: &str, target: &str) -> Option<Vec<String>> {
    let from = ids.iter().position(|id| id == moved)?;
    let to = ids.iter().position(|id| id == target)?;
    if from == to {
        return None;
    }
    let mut ids = ids.to_vec();
    let id = ids.remove(from);
    ids.insert(to, id);
    Some(ids)
}

impl Window {
    /// Fill the switcher and the actions for the list shown.
    pub fn show_task_lists(&self, lists: &[Value], shown: &str, completed: bool) {
        let panels = &self.panels;
        let menu = gio::Menu::new();
        let choices = gio::Menu::new();
        for list in lists {
            // A mnemonic is not wanted in what the user wrote.
            let item = gio::MenuItem::new(Some(&list_name(list).replace('_', "__")), None);
            item.set_action_and_target_value(
                Some("win.task-list"),
                Some(&str_of(list, "id").to_variant()),
            );
            choices.append_item(&item);
        }
        menu.append_section(None, &choices);
        let more = gio::Menu::new();
        more.append(Some("New List…"), Some("win.task-list-new"));
        menu.append_section(None, &more);
        panels.tasks_switch.set_menu_model(Some(&menu));
        panels.task_list_action.set_state(&shown.to_variant());

        let list = lists.iter().find(|list| str_of(list, "id") == shown);
        let at = lists.iter().position(|list| str_of(list, "id") == shown);
        let ids = lists.iter().map(|list| str_of(list, "id")).collect();
        panels.list_ids.replace(ids);
        // A synced list is its server's to name and delete.
        let own = list.is_some_and(|list| list["provider"].is_null());
        for (name, enabled) in [
            ("task-list-rename", own),
            ("task-list-delete", own && lists.len() > 1),
            ("task-list-up", at.is_some_and(|at| at > 0)),
            ("task-list-down", at.is_some_and(|at| at + 1 < lists.len())),
            ("task-list-clear", completed && !self.panels.read_only.get()),
        ] {
            let action = self
                .window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>();
            if let Some(action) = action {
                action.set_enabled(enabled);
            }
        }
    }

    pub fn wire_task_lists(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.panels
            .task_list_action
            .connect_activate(move |_, target| {
                let (Some(w), Some(id)) = (w.upgrade(), target.and_then(|id| id.get::<String>()))
                else {
                    return;
                };
                w.show_task_list(&id);
            });
        self.window.add_action(&self.panels.task_list_action);
        self.action("task-list-new", |w| w.clone().new_task_list());
        self.action("task-list-rename", |w| w.clone().rename_task_list());
        self.action("task-list-delete", |w| w.clone().delete_task_list());
        self.action("task-list-clear", |w| w.clone().clear_completed_tasks());
        self.action("task-list-up", |w| w.move_task_list(-1));
        self.action("task-list-down", |w| w.move_task_list(1));
    }

    /// Move the list shown among the others.
    fn move_task_list(self: &Rc<Self>, step: i32) {
        let shown = self.panels.list_id.borrow().clone();
        let ids = {
            let ids = self.panels.list_ids.borrow();
            ids.iter()
                .position(|id| *id == shown)
                .and_then(|at| ids.get(at.checked_add_signed(step as isize)?))
                .and_then(|target| moved_to(&ids, &shown, target))
        };
        let Some(ids) = ids else { return };
        let w = self.clone();
        glib::spawn_future_local(async move {
            let params = json!({ "list_ids": ids });
            if let Err(err) = w.core.call("tasks.listReorder", params).await {
                w.task_error(&err);
            }
            w.load_tasks();
        });
    }

    fn show_task_list(self: &Rc<Self>, id: &str) {
        self.panels.picked_list.replace(id.to_string());
        self.finish_task("");
        self.clone().load_tasks();
    }

    fn new_task_list(self: Rc<Self>) {
        glib::spawn_future_local(async move {
            let Some(title) =
                ask::text(&self.front(), "New List", "", "List Name", "", "Create").await
            else {
                return;
            };
            match self
                .core
                .call("tasks.listCreate", json!({ "title": title }))
                .await
            {
                Ok(made) => {
                    let id = match str_of(&made["list"], "id") {
                        id if id.is_empty() => str_of(&made, "id"),
                        id => id,
                    };
                    self.show_task_list(&id);
                }
                Err(err) => self.task_error(&err),
            }
        });
    }

    fn rename_task_list(self: Rc<Self>) {
        let (id, old) = (
            self.panels.list_id.borrow().clone(),
            self.panels.tasks_title.label().to_string(),
        );
        glib::spawn_future_local(async move {
            let title = ask::text(
                &self.front(),
                "Rename List",
                "",
                "List Name",
                &old,
                "Rename",
            )
            .await;
            let Some(title) = title.filter(|title| *title != old) else {
                return;
            };
            let params = json!({ "list_id": id, "title": title });
            if let Err(err) = self.core.call("tasks.listRename", params).await {
                self.task_error(&err);
            }
            self.load_tasks();
        });
    }

    /// Delete the list shown, with its tasks. Undo brings all of it back, so
    /// this doesn't ask first.
    fn delete_task_list(self: Rc<Self>) {
        let id = self.panels.list_id.borrow().clone();
        glib::spawn_future_local(async move {
            let answer = self
                .core
                .call("tasks.listDelete", json!({ "list_id": id }))
                .await;
            match answer {
                Ok(answer) => self.notify(undoable("List deleted", &answer)),
                Err(err) => self.task_error(&err),
            }
            self.load_tasks();
        });
    }

    fn clear_completed_tasks(self: Rc<Self>) {
        let id = self.panels.list_id.borrow().clone();
        glib::spawn_future_local(async move {
            let answer = self
                .core
                .call("tasks.clearCompleted", json!({ "list_id": id }))
                .await;
            match answer {
                Ok(answer) => self.notify(undoable("Completed tasks cleared", &answer)),
                Err(err) => self.task_error(&err),
            }
            self.load_tasks();
        });
    }

    /// Let an open task be dragged to another place in its list, or moved
    /// there with Alt+Up and Alt+Down.
    pub fn sortable_task(self: &Rc<Self>, row: &gtk::ListBoxRow, task_id: &str) {
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .build();
        let id = task_id.to_string();
        drag.connect_prepare(move |_, _, _| {
            Some(gdk::ContentProvider::for_value(
                &DraggedTask(id.clone()).to_value(),
            ))
        });
        let dragged = row.downgrade();
        drag.connect_drag_begin(move |source, _| {
            if let Some(row) = dragged.upgrade() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), 12, 12);
            }
        });
        row.add_controller(drag);
        let drop = gtk::DropTarget::new(DraggedTask::static_type(), gdk::DragAction::MOVE);
        let (w, target) = (Rc::downgrade(self), task_id.to_string());
        drop.connect_drop(move |_, value, _, _| {
            let (Some(w), Ok(moved)) = (w.upgrade(), value.get::<DraggedTask>()) else {
                return false;
            };
            w.reorder_task(&moved.0, &target)
        });
        row.add_controller(drop);
        let keys = gtk::EventControllerKey::new();
        let (w, moved) = (Rc::downgrade(self), task_id.to_string());
        keys.connect_key_pressed(move |_, key, _, held| {
            let step = match key {
                gdk::Key::Up => -1,
                gdk::Key::Down => 1,
                _ => return glib::Propagation::Proceed,
            };
            let Some(w) = w
                .upgrade()
                .filter(|_| held.contains(gdk::ModifierType::ALT_MASK))
            else {
                return glib::Propagation::Proceed;
            };
            let target = {
                let ids = w.panels.open_tasks.borrow();
                ids.iter()
                    .position(|id| *id == moved)
                    .and_then(|at| ids.get((at as i32 + step) as usize).cloned())
            };
            if let Some(target) = target {
                w.reorder_task(&moved, &target);
            }
            glib::Propagation::Stop
        });
        row.add_controller(keys);
    }

    /// Put `moved` where `target` is. Whether that changes anything.
    fn reorder_task(self: &Rc<Self>, moved: &str, target: &str) -> bool {
        let Some(ids) = moved_to(&self.panels.open_tasks.borrow(), moved, target) else {
            return false;
        };
        self.panels.open_tasks.replace(ids.clone());
        let (w, list) = (self.clone(), self.panels.list_id.borrow().clone());
        glib::spawn_future_local(async move {
            let params = json!({ "list_id": list, "task_ids": ids });
            if let Err(err) = w.core.call("tasks.reorder", params).await {
                w.task_error(&err);
            }
            w.load_tasks();
        });
        true
    }
}

/// What is dragged: a task by its ID, so text from elsewhere isn't taken for
/// one.
#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "MeronDraggedTask")]
struct DraggedTask(String);

fn undoable(text: &'static str, answer: &Value) -> Notice {
    let restore = &answer["restore"];
    Notice {
        text,
        undo: (!restore.is_null()).then(|| ("tasks.restore", json!({ "restore": restore }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_gone_gives_way_to_the_default() {
        let lists = json!({
            "default_list_id": "a",
            "lists": [{ "id": "a" }, { "id": "b" }],
        });
        assert_eq!(shown_list(&lists, "b"), "b");
        assert_eq!(shown_list(&lists, "gone"), "a");
        assert_eq!(shown_list(&lists, ""), "a");
    }

    #[test]
    fn a_task_takes_the_place_it_is_dropped_on() {
        let ids = ["a", "b", "c"].map(String::from);
        assert_eq!(moved_to(&ids, "a", "c").unwrap(), ["b", "c", "a"]);
        assert_eq!(moved_to(&ids, "c", "a").unwrap(), ["c", "a", "b"]);
        assert_eq!(moved_to(&ids, "a", "a"), None);
        assert_eq!(moved_to(&ids, "gone", "a"), None);
    }

    #[test]
    fn a_synced_list_says_whose_it_is() {
        assert_eq!(list_name(&json!({ "title": "Home" })), "Home");
        assert_eq!(
            list_name(&json!({ "title": "Home", "account": "ann@example.com" })),
            "Home — ann@example.com"
        );
    }
}
