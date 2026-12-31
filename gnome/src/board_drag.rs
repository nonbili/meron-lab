//! Dragging on the board: cards between columns, and columns to another place.

use super::Window;
use super::board::Column;
use super::boards::{Card, ColumnSpec, Dropped, dropped};
use super::web_columns::Placed;
use adw::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;

impl Window {
    /// While a card or a column is held at the board's edge, the board
    /// scrolls that way, unless the user locked it.
    pub(super) fn scroll_while_dragging(self: &Rc<Self>) {
        const EDGE: f64 = 60.0;
        const STEP: f64 = 14.0;
        let Some(scroll) = self
            .board
            .columns_box
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return;
        };
        let at: Rc<Cell<Option<f64>>> = Rc::default();
        let over = gtk::DropControllerMotion::new();
        let (w, seen, scrolled) = (Rc::downgrade(self), at.clone(), scroll.downgrade());
        over.connect_enter(move |_, x, _| {
            if seen.replace(Some(x)).is_some() {
                return;
            }
            let Some(scroll) = scrolled.upgrade() else {
                return;
            };
            let (w, at) = (w.clone(), seen.clone());
            scroll.add_tick_callback(move |scroll, _| {
                let (Some(x), Some(w)) = (at.get(), w.upgrade()) else {
                    return glib::ControlFlow::Break;
                };
                if !w.board.lock_scroll.get() {
                    let moving = scroll.hadjustment();
                    if x < EDGE {
                        moving.set_value(moving.value() - STEP);
                    } else if x > scroll.width() as f64 - EDGE {
                        moving.set_value(moving.value() + STEP);
                    }
                }
                glib::ControlFlow::Continue
            });
        });
        let seen = at.clone();
        over.connect_motion(move |_, x, _| seen.set(Some(x)));
        over.connect_leave(move |_| at.set(None));
        scroll.add_controller(over);
    }

    /// Let the column's cards be dragged to another.
    pub(super) fn carry_cards(self: &Rc<Self>, column: &Rc<Column>, made: &[usize]) {
        let threads = column.threads.borrow();
        for at in made {
            let (Some(row), Some(card)) = (
                column.list.row_at_index(*at as i32),
                threads.get(*at).and_then(Card::of),
            ) else {
                continue;
            };
            let source = gtk::DragSource::new();
            source.set_actions(gtk::gdk::DragAction::MOVE | gtk::gdk::DragAction::COPY);
            // Of this app alone: which card it is, the board knows.
            source.connect_prepare(|_, _, _| {
                let held = glib::BoxedAnyObject::new(());
                Some(gtk::gdk::ContentProvider::for_value(&held.to_value()))
            });
            let (w, from, held) = (Rc::downgrade(self), Rc::downgrade(column), row.downgrade());
            source.connect_drag_begin(move |source, _| {
                let (Some(w), Some(from), Some(row)) =
                    (w.upgrade(), from.upgrade(), held.upgrade())
                else {
                    return;
                };
                // As it looks now, before it dims.
                let picture = gtk::WidgetPaintable::new(Some(&row)).current_image();
                source.set_icon(Some(&picture), 24, 24);
                row.add_css_class("dragging");
                w.board.carried.replace(Some((from, card.clone())));
            });
            let (w, held) = (Rc::downgrade(self), row.downgrade());
            source.connect_drag_end(move |_, _, _| {
                if let Some(row) = held.upgrade() {
                    row.remove_css_class("dragging");
                }
                if let Some(w) = w.upgrade() {
                    w.board.carried.replace(None);
                    if w.board.redraw.replace(false) {
                        w.load_board();
                    }
                }
            });
            row.add_controller(source);
        }
    }

    /// Let cards of other columns be dropped on this one: moved to its
    /// folder, or copied with Ctrl held, as in Meron.
    pub(super) fn take_cards(self: &Rc<Self>, column: &Rc<Column>) {
        use gtk::gdk::DragAction;
        let target = gtk::DropTarget::new(
            glib::BoxedAnyObject::static_type(),
            DragAction::MOVE | DragAction::COPY,
        );
        // With Ctrl held, copying is the one action left.
        let copies = |target: &gtk::DropTarget| {
            target
                .current_drop()
                .is_some_and(|drop| !drop.actions().contains(DragAction::MOVE))
        };
        let (w, to) = (Rc::downgrade(self), Rc::downgrade(column));
        let outcome = Rc::new(move |copy: bool| {
            let (w, to) = (w.upgrade()?, to.upgrade()?);
            let (from, card) = w.board.carried.borrow().clone()?;
            let what = dropped(&from.spec, &to.spec, &card, &w.accounts.borrow(), copy);
            Some((w, to, card, what))
        });
        let shown = outcome.clone();
        let mark = Rc::new(move |target: &gtk::DropTarget| {
            let copy = copies(target);
            if let Some((_, to, _, what)) = shown(copy) {
                if matches!(what, Dropped::Nothing | Dropped::Refused(_)) {
                    to.widget.remove_css_class("drop-here");
                } else {
                    to.widget.add_css_class("drop-here");
                }
            }
            if copy {
                DragAction::COPY
            } else {
                DragAction::MOVE
            }
        });
        let marking = mark.clone();
        target.connect_enter(move |target, _, _| marking(target));
        target.connect_motion(move |target, _, _| mark(target));
        let left = Rc::downgrade(column);
        target.connect_leave(move |_| {
            if let Some(column) = left.upgrade() {
                column.widget.remove_css_class("drop-here");
            }
        });
        target.connect_drop(move |target, _, _, _| {
            let Some((w, to, card, what)) = outcome(copies(target)) else {
                return false;
            };
            to.widget.remove_css_class("drop-here");
            match what {
                Dropped::Nothing => false,
                Dropped::Refused(why) => {
                    w.say(why);
                    false
                }
                what => {
                    let name = w.column_place(&to.spec);
                    glib::spawn_future_local(w.drop_card(card, to.spec.clone(), name, what));
                    true
                }
            }
        });
        column.widget.add_controller(target);
    }

    /// Columns are reordered by dragging them by their header, as in Meron.
    /// The column dims while it is carried, and goes along as it does (see
    /// `move_columns_live`).
    pub(super) fn make_draggable(self: &Rc<Self>, column: &gtk::Box, head: &gtk::Box) {
        let source = gtk::DragSource::new();
        source.set_actions(gtk::gdk::DragAction::MOVE);
        // Of this app alone: which column it is, the board knows.
        source.connect_prepare(|_, _, _| {
            Some(gtk::gdk::ContentProvider::for_value(&0u64.to_value()))
        });
        let (w, carried) = (Rc::downgrade(self), column.downgrade());
        source.connect_drag_begin(move |source, _| {
            let (Some(w), Some(carried)) = (w.upgrade(), carried.upgrade()) else {
                return;
            };
            let picture = gtk::WidgetPaintable::new(Some(&carried)).current_image();
            source.set_icon(Some(&picture), 24, 24);
            carried.add_css_class("dragging");
            let before = w.board.columns_drawn();
            w.board.moving.replace(Some((carried, before)));
        });
        let (w, carried) = (Rc::downgrade(self), column.downgrade());
        source.connect_drag_end(move |_, _, _| {
            if let Some(carried) = carried.upgrade() {
                carried.remove_css_class("dragging");
            }
            // Let go of elsewhere, or given up: back where it was.
            if let Some(w) = w.upgrade()
                && w.board.moving.take().is_some()
            {
                w.place_web_columns();
            }
        });
        // By its name too, which is a button.
        source.set_propagation_phase(gtk::PropagationPhase::Capture);
        head.add_controller(source);

        // One partly out of view comes into it by a click there, as in Meron.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (w, clicked) = (Rc::downgrade(self), column.downgrade());
        click.connect_released(move |_, _, _, _| {
            if let (Some(w), Some(column)) = (w.upgrade(), clicked.upgrade()) {
                w.bring_into_view(&column);
            }
        });
        head.add_controller(click);
    }

    /// While a column is dragged over the board, the others make room for it
    /// where it would land, as in Meron. It stays there once let go.
    pub(super) fn move_columns_live(self: &Rc<Self>) {
        let target = gtk::DropTarget::new(u64::static_type(), gtk::gdk::DragAction::MOVE);
        let w = Rc::downgrade(self);
        // The frame it last moved in: until the next one, the columns are
        // still where they were.
        let moved_in = Cell::new(-1);
        let follow = Rc::new(move |x: f64| {
            let action = gtk::gdk::DragAction::MOVE;
            let Some(w) = w.upgrade() else { return action };
            let Some((carried, _)) = w.board.moving.borrow().clone() else {
                return action;
            };
            let columns = &w.board.columns_box;
            let frame = columns
                .frame_clock()
                .map_or(0, |clock| clock.frame_counter());
            let drawn = w.board.columns_drawn();
            let over = drawn.iter().position(|column| {
                column
                    .compute_bounds(columns)
                    .is_some_and(|at| f64::from(at.x()) <= x && x < f64::from(at.x() + at.width()))
            });
            let from = drawn.iter().position(|column| *column == carried);
            let (Some(over), Some(from)) = (over, from) else {
                return action;
            };
            if over == from || moved_in.get() == frame {
                return action;
            }
            let landing = &drawn[over];
            let Some(at) = landing.compute_bounds(columns) else {
                return action;
            };
            let width = f64::from(at.width());
            // From the side a line begins on.
            let within = match columns.direction() {
                gtk::TextDirection::Rtl => f64::from(at.x()) + width - x,
                _ => x - f64::from(at.x()),
            };
            if passes(from < over, within, width, f64::from(carried.width())) {
                moved_in.set(frame);
                let before = if from < over {
                    Some(landing.clone())
                } else {
                    over.checked_sub(1).map(|at| drawn[at].clone())
                };
                columns.reorder_child_after(&carried, before.as_ref());
            }
            action
        });
        // Where the pointer was last, and how far the board was scrolled then:
        // held at an edge, it stays while the columns go by under it.
        let scrolled = self
            .board
            .columns_box
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
            .map(|scroll| scroll.hadjustment());
        let last = Rc::new(Cell::new((0.0, 0.0)));
        let follow = {
            let (last, scrolled) = (last.clone(), scrolled.clone());
            Rc::new(move |x: f64| {
                last.set((
                    x,
                    scrolled.as_ref().map_or(0.0, |scrolled| scrolled.value()),
                ));
                follow(x)
            })
        };
        if let Some(scrolled) = &scrolled {
            let follow = Rc::downgrade(&follow);
            scrolled.connect_value_changed(move |scrolled| {
                let (x, from) = last.get();
                if let Some(follow) = follow.upgrade() {
                    follow(x + scrolled.value() - from);
                }
            });
        }
        let (entered, dropped) = (follow.clone(), follow.clone());
        target.connect_enter(move |_, x, _| entered(x));
        target.connect_motion(move |_, x, _| follow(x));
        let w = Rc::downgrade(self);
        target.connect_drop(move |_, _, x, _| {
            dropped(x);
            let Some(w) = w.upgrade() else { return false };
            let Some((carried, before)) = w.board.moving.take() else {
                return false;
            };
            let now = w.board.columns_drawn();
            let Some(at) = now.iter().position(|column| *column == carried) else {
                return false;
            };
            // Beside the same one it is beside now: columns of accounts not
            // here, which aren't drawn, keep their places.
            now == before
                || match at.checked_sub(1) {
                    Some(earlier) => w.move_column(&carried, &now[earlier], true),
                    None => now
                        .get(1)
                        .is_some_and(|next| w.move_column(&carried, next, false)),
                }
        });
        // Before a web page takes what is dragged over it for its own.
        target.set_propagation_phase(gtk::PropagationPhase::Capture);
        self.board.columns_box.add_controller(target);
    }

    /// Put a column before or after another, as the board and the web columns
    /// are then kept.
    fn move_column(self: &Rc<Self>, moved: &gtk::Box, landing: &gtk::Box, after: bool) -> bool {
        let mut order = self.arranged();
        let at = |order: &[Placed], widget: &gtk::Box| {
            order
                .iter()
                .position(|placed| self.widget_of(placed).as_ref() == Some(widget))
        };
        let Some(from) = at(&order, moved).filter(|_| moved != landing) else {
            return false;
        };
        let placed = order.remove(from);
        let Some(to) = at(&order, landing) else {
            return false;
        };
        order.insert(to + usize::from(after), placed);
        let mail: Vec<ColumnSpec> = order
            .iter()
            .filter_map(|placed| match placed {
                Placed::Mail(spec) => Some(spec.clone()),
                Placed::Web(_) => None,
            })
            .collect();
        if mail != self.columns_shown() {
            let mail = mail.clone();
            self.change_columns(|columns| *columns = mail);
        }
        self.keep_web_order(&order);
        self.draw_columns(&mail);
        true
    }
}

/// Whether a column `carried` wide, held at `x` over another `width` wide,
/// has gone far enough to change places with it. `onward` when it comes from
/// before that one. Of unlike widths, the pointer may still be over the other
/// one then, but not where it would send them back.
fn passes(onward: bool, x: f64, width: f64, carried: f64) -> bool {
    if onward {
        x >= (width - carried).min(width / 2.0)
    } else {
        x <= carried.max(width / 2.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carried_column_changes_places_once() {
        // As wide as the other, wide over narrow, and narrow over wide.
        for (width, carried) in [(360.0, 360.0), (48.0, 360.0), (360.0, 48.0)] {
            let mut x = 0.0;
            while x < width {
                // Where the pointer is over the other one after it moved, if
                // it still is, doesn't send them back.
                let after = x + carried + 8.0;
                if passes(true, x, width, carried) && after < width {
                    assert!(
                        !passes(false, after, width, carried),
                        "{width} {carried} {x}"
                    );
                }
                let after = x - carried - 8.0;
                if passes(false, x, width, carried) && after >= 0.0 {
                    assert!(
                        !passes(true, after, width, carried),
                        "{width} {carried} {x}"
                    );
                }
                x += 1.0;
            }
            assert!(passes(true, width - 1.0, width, carried));
            assert!(passes(false, 0.0, width, carried));
        }
    }
}
