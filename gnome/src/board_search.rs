//! Searching and filtering the board: its own search field, the filter of each
//! column, and the saved searches among them.

use super::board::{Column, Filter};
use super::boards::{ColumnSpec, one_line};
use super::i18n::t;
use super::{Load, Window, ask};
use adw::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// What a column's own menu has it show, over the board's filters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct OwnFilter {
    pub(super) filter: Option<Filter>,
    pub(super) attachments: Option<bool>,
}

impl Window {
    /// The board search's options, plus Meron's "Search in" (every column or
    /// one) and "Save Search as Column".
    pub(super) fn wire_board_search(self: &Rc<Self>) {
        let field = &self.board.search_field;
        self.wire_search_options(field);
        let label = gtk::Label::builder()
            .label(t("search.searchIn"))
            .hexpand(true)
            .xalign(0.0)
            .build();
        field.options.scope.append(&label);
        field.options.scope.append(&self.board.scope_choice);

        // While the columns are listed, the choice jumps to the first and back.
        let listing = Rc::new(Cell::new(false));
        let w = self.clone();
        let filling = listing.clone();
        let follow =
            Rc::new(move |choice: &gtk::DropDown| {
                if filling.get() {
                    return;
                }
                let column = match choice.selected() {
                    0 | gtk::INVALID_LIST_POSITION => None,
                    at => w.board.columns.borrow().get(at as usize - 1).cloned(),
                };
                let changed = match (w.board.search_column.borrow().as_ref(), column.as_ref()) {
                    (Some(a), Some(b)) => !Rc::ptr_eq(a, b),
                    (a, b) => a.is_some() != b.is_some(),
                };
                w.board
                    .save_sensitive(column.as_ref().map(|column| &column.spec).is_some_and(
                        |spec| spec.query.is_none() && !spec.starred() && !spec.of_chats(),
                    ));
                w.limit_search(column.clone());
                if let Some(column) = column.filter(|c| changed && c.minimized.get()) {
                    column.widen();
                    // Widening it took the focus out of the options.
                    choice.grab_focus();
                }
                if changed && !w.board.search.text().is_empty() {
                    w.clone().load_board();
                }
            });
        let chosen = follow.clone();
        self.board
            .scope_choice
            .connect_selected_notify(move |choice| chosen(choice));

        // The choice lists the columns there are when the options open.
        let w = self.clone();
        field
            .options
            .button
            .popover()
            .expect("options have a popover")
            .connect_show(move |_| {
                let columns = w.board.columns.borrow();
                let mut names = vec![t("kanban.searchScope.allColumns").to_string()];
                names.extend(columns.iter().map(|column| w.column_place(&column.spec)));
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let chosen = w.board.search_column.borrow().as_ref().and_then(|column| {
                    columns
                        .iter()
                        .position(|c| Rc::ptr_eq(c, column))
                        .map(|at| at as u32 + 1)
                });
                let choice = &w.board.scope_choice;
                listing.set(true);
                choice.set_model(Some(&gtk::StringList::new(&names)));
                choice.set_selected(chosen.unwrap_or(0));
                listing.set(false);
                follow(choice);
            });
        self.board.save_sensitive(false);

        let w = self.clone();
        self.board
            .search_chip
            .connect_remove(&field.entry, move || {
                w.limit_search(None);
                w.board.search.grab_focus();
                if !w.board.search.text().is_empty() {
                    w.clone().load_board();
                }
            });

        // A saved search lives in one column's account and folder, as in Meron.
        let w = self.clone();
        field.options.save.connect_clicked(move |_| {
            let column = w.board.search_column.borrow().clone();
            let Some(column) = column else { return };
            let w = w.clone();
            glib::spawn_future_local(async move {
                // What the form says, which may not be searched for yet.
                if let Some(query) = w.built_query(&w.board.search_field).await {
                    w.save_search(&column.spec, &query);
                }
            });
        });
    }

    /// Filter the board by one of its buttons: every column, those with a
    /// filter of their own too.
    pub(super) fn filter_board(self: &Rc<Self>, at: usize) {
        self.board.filters[at].set_active(true);
        self.board
            .filter
            .set([Filter::All, Filter::Unread, Filter::Starred][at]);
        self.clear_own_filters(|own| own.filter = None);
        self.clone().load_board();
    }

    pub(super) fn clear_own_filters(&self, clear: impl Fn(&mut OwnFilter)) {
        self.board
            .own_filters
            .borrow_mut()
            .values_mut()
            .for_each(clear);
        for column in self.board.columns.borrow().iter() {
            self.show_column_filter(column);
        }
    }

    fn own_filter(&self, spec: &ColumnSpec) -> OwnFilter {
        let own = self.board.own_filters.borrow();
        own.get(spec).copied().unwrap_or_default()
    }

    /// Columns that are of something else now keep their own filters.
    pub(super) fn move_own_filters(&self, moved: &[(ColumnSpec, ColumnSpec)]) {
        let now = moved_filters(&self.board.own_filters.borrow(), moved);
        self.board.own_filters.replace(now);
    }

    /// Change what a column shows by its own menu.
    pub(super) fn filter_column(
        self: &Rc<Self>,
        column: Rc<Column>,
        change: impl FnOnce(&mut OwnFilter),
    ) {
        change(
            self.board
                .own_filters
                .borrow_mut()
                .entry(column.spec.clone())
                .or_default(),
        );
        self.show_column_filter(&column);
        self.clone().load_column(column, Load::Quiet);
    }

    /// Limit the board's search to one column, which a chip in it then names,
    /// or to none.
    pub(super) fn limit_search(&self, column: Option<Rc<Column>>) {
        let chip = &self.board.search_chip;
        let hint = match &column {
            Some(column) => {
                let place = self.column_place(&column.spec);
                // The avatar doesn't tell the service of chats.
                let name = if column.spec.of_chats() {
                    place.clone()
                } else {
                    self.column_title(&column.spec)
                };
                chip.show(&column.avatar, &name, &place);
                t("kanban.actions.searchColumn")
            }
            None => {
                chip.hide();
                t("kanban.searchBoardAction")
            }
        };
        self.board.search.set_placeholder_text(Some(hint));
        self.board.search_column.replace(column);
    }

    /// Keep the search for `query` as a column of its own, beside the one of
    /// `of`, which it searches.
    pub(super) fn save_search(self: &Rc<Self>, of: &ColumnSpec, query: &str) {
        let query = one_line(query);
        if query.is_empty() {
            return;
        }
        if let Some(popover) = self.board.search_field.options.button.popover() {
            popover.popdown();
        }
        let mut spec = of.clone();
        spec.query = Some(query);
        if self.columns_shown().contains(&spec) {
            return;
        }
        // One of the whole board stays, as in Meron.
        let limited = self.board.search_column.borrow().is_some();
        if limited {
            self.limit_search(None);
            self.board.search.set_text("");
        }
        self.change_columns(|columns| {
            let at = columns.iter().position(|other| other == of);
            columns.insert(at.map_or(columns.len(), |at| at + 1), spec);
        });
        self.redraw_columns();
    }

    /// Mail that a search found may be elsewhere now, or no longer match: have
    /// it searched again as `marks_ended` is told of the last on its way. With
    /// `moved`, only where other folders are searched too.
    pub(super) fn search_is_stale(&self, moved: bool) {
        let starred = *self.folder.borrow() == super::Shown::Starred;
        if !moved || self.on_board() || self.search_all.get() || starred {
            self.board.search_stale.set(true);
        }
    }

    /// The servers are asked, as the store may not have all that was found.
    pub(super) fn search_again(self: &Rc<Self>) {
        if self.on_board() {
            let columns = self.board.columns.borrow().clone();
            for column in columns.into_iter().filter(|column| column.live.get()) {
                self.clone().load_column(column, Load::Fetch);
            }
        } else if self.people_shown().is_none() && !self.search.text().trim().is_empty() {
            let account = self.show_title().1.unwrap_or_default();
            let starred = *self.folder.borrow() == super::Shown::Starred;
            let there = !starred && self.searches_server(&account);
            self.clone()
                .load_threads(if there { Load::Fetch } else { Load::Quiet });
        }
    }

    /// Whether a column is filtered by its own menu, on its button.
    pub(super) fn show_column_filter(&self, column: &Column) {
        let own = self.own_filter(&column.spec);
        let on = own.filter.is_some_and(|own| own != Filter::All) || own.attachments == Some(true);
        if on {
            column.menu.add_css_class("filter-on");
        } else {
            column.menu.remove_css_class("filter-on");
        }
    }

    /// Change what a saved search looks for.
    pub(super) fn edit_search(self: &Rc<Self>, spec: &ColumnSpec) {
        let (w, spec) = (self.clone(), spec.clone());
        glib::spawn_future_local(async move {
            let typed = ask::text(
                &w.window,
                t("kanban.actions.editSearch"),
                "",
                t("kanban.actions.search"),
                spec.query.as_deref().unwrap_or_default(),
                t("buttons.save"),
            )
            .await;
            let Some(typed) = typed.map(|typed| one_line(&typed)) else {
                return;
            };
            let mut changed = spec.clone();
            changed.query = Some(typed);
            let columns = w.columns_shown();
            if columns.contains(&changed) || !columns.contains(&spec) {
                return;
            }
            w.change_columns(|columns| {
                if let Some(at) = columns.iter().position(|other| *other == spec) {
                    columns[at] = changed.clone();
                }
            });
            w.move_own_filters(&[(spec.clone(), changed.clone())]);
            w.redraw_switched(&spec, &changed);
        });
    }

    /// What a column shows: by its own menu, or the board's filters.
    pub(super) fn column_filter(&self, column: &Column) -> (Filter, bool) {
        let own = self.own_filter(&column.spec);
        let (filter, attachments) = self.board_filter();
        (
            own.filter.unwrap_or(filter),
            own.attachments.unwrap_or(attachments),
        )
    }
}

/// A saved search narrowed by what is typed. The core reads each side of a
/// line starting with AND as a search of its own, so nothing left open in the
/// saved one reaches into the other.
pub(super) fn narrowed(saved: Option<&str>, typed: &str) -> String {
    let typed = typed.trim();
    let Some(saved) = saved else {
        return typed.to_string();
    };
    // A leading OR would be a stray word there.
    let mut extra = typed;
    while let Some(rest) = extra.strip_prefix("OR") {
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            break;
        }
        extra = rest.trim_start();
    }
    if extra.is_empty() {
        saved.to_string()
    } else {
        format!("{saved}\nAND {extra}")
    }
}

/// The filters after columns moved, each given as it was and as it is now. One
/// it was before may be on another board still.
fn moved_filters(
    own: &HashMap<ColumnSpec, OwnFilter>,
    moved: &[(ColumnSpec, ColumnSpec)],
) -> HashMap<ColumnSpec, OwnFilter> {
    let mut now = own.clone();
    for (from, to) in moved {
        match own.get(from) {
            Some(filter) => now.insert(to.clone(), *filter),
            // Left from when a column was here before.
            None => now.remove(to),
        };
    }
    now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_of_something_else_keeps_its_own_filter() {
        let spec = |folder| ColumnSpec::new("ann@example.com", folder);
        let unread = OwnFilter {
            filter: Some(Filter::Unread),
            attachments: None,
        };
        let own = HashMap::from([(spec("A"), unread)]);
        let now = moved_filters(&own, &[(spec("A"), spec("B")), (spec("B"), spec("A"))]);
        assert_eq!(now, HashMap::from([(spec("B"), unread)]));
        let now = moved_filters(&own, &[(spec("A"), spec("C"))]);
        assert_eq!(now.get(&spec("C")), Some(&unread));
        // One that had none doesn't take on what was left there.
        assert!(moved_filters(&own, &[(spec("C"), spec("A"))]).is_empty());
    }

    #[test]
    fn a_search_narrows_the_saved_one() {
        assert_eq!(narrowed(None, " bob "), "bob");
        assert_eq!(narrowed(Some("from:ann"), " "), "from:ann");
        assert_eq!(narrowed(Some("a OR b"), "bob"), "a OR b\nAND bob");
        assert_eq!(narrowed(Some("a"), "OR OR bob"), "a\nAND bob");
        assert_eq!(narrowed(Some("a"), "ORDER"), "a\nAND ORDER");
        assert_eq!(narrowed(Some("a"), "OR"), "a");
    }
}
