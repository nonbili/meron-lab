//! The few style touches on top of libadwaita. Colors come only from
//! libadwaita's variables, so the desktop's accent, light/dark mode and high
//! contrast all carry through.

const CSS: &str = r#"
/* The icon strip on the left, as in Meron: Compose on top, then a round
   icon per mailbox with its unread count as a badge. */
.rail {
  background-color: var(--sidebar-bg-color);
}
.rail headerbar {
  background: none;
  box-shadow: none;
}
/* Kept narrow, about Meron's width: 40 px buttons with 8 px either side. */
.rail headerbar {
  padding-left: 0;
  padding-right: 0;
}
.compose,
.rail-button {
  min-width: 40px;
  min-height: 40px;
  padding: 0;
  border-radius: 12px;
  margin: 2px 8px 8px;
}
.rail-button {
  margin: 8px 8px 10px;
}
.rail-list {
  background: none;
  padding: 6px 6px;
}
.rail-list > row {
  border-radius: 12px;
  padding: 2px;
  margin: 0 0 4px;
}
/* The open view (mail, an account, the board or the calendar) is the one
   highlighted button in the strip. */
.rail-list > row:selected,
.rail-button:checked {
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
}
/* Its unread badge turns around so it still stands out. */
.rail-list > row:selected .rail-badge {
  color: var(--accent-bg-color);
  background-color: var(--accent-fg-color);
}
.rail-badge {
  font-size: 0.7em;
  font-weight: bold;
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
  border-radius: 999px;
  padding: 0 5px;
  min-width: 10px;
}

.mailbox-title {
  margin: 8px 8px 0;
}
/* Lined up with the text of the folder button it stands in for. */

/* Threads sit on the bright view surface, with roomy rounded rows. */
.thread-pane {
  background-color: var(--view-bg-color);
}
.thread-list {
  background: none;
  padding: 6px;
}
.thread-list > row {
  border-radius: 12px;
  padding: 10px 12px;
  margin-bottom: 2px;
}
.thread-list > row:selected {
  background-color: color-mix(in srgb, var(--accent-bg-color) 16%, transparent);
  color: inherit;
}

.thread-list > row.picked,
.kanban-list > row.picked {
  background-color: color-mix(in srgb, var(--accent-bg-color) 28%, transparent);
  box-shadow: inset 0 0 0 2px var(--accent-bg-color);
}

.reaction {
  padding: 1px 8px;
  border-radius: 999px;
  background: alpha(currentColor, 0.08);
}

/* Read rows are toned down and unread ones semibold, as in Meron. */
.unread {
  font-weight: 600;
}
.read {
  opacity: 0.85;
}
.star {
  color: #e5a50a;
}
.count-badge {
  font-size: 0.8em;
  font-weight: bold;
  color: var(--accent-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 16%, transparent);
  border-radius: 999px;
  padding: 1px 7px;
}

.scheduled-message {
  padding: 12px 18px 18px;
}
/* A tag, on a conversation and in lists. */
.tag {
  padding: 1px 8px;
  min-height: 0;
  border-radius: 999px;
  background: alpha(currentColor, 0.1);
}
/* A message's own menu keeps its time line as low as it was. */
.message-menu,
.message-menu > button {
  min-height: 20px;
  min-width: 20px;
  padding: 0 2px;
}
/* A picture behind a conversation is toned down, so what lies on it reads. */
.wallpaper {
  opacity: 0.35;
}
/* The conversation: message cards on the window's softer background. */
.conversation {
  margin: 18px 12px 24px;
}
.message-card {
  padding: 18px 20px;
}
/* The tab that follows the selection in the list, as preview tabs are
   commonly shown. */
tabbar tab.preview label {
  font-style: italic;
}
/* libadwaita drops a lone tab's background, as its tab bar normally hides
   with a single tab. Ours always shows, so a lone tab keeps looking like
   one, the same as a selected tab among several. */
tabbar tabbox.single-tab tab:selected {
  background-color: color-mix(in srgb, currentColor 10%, transparent);
}
tabbar tabbox.single-tab tab:selected:hover {
  background-color: color-mix(in srgb, currentColor 13%, transparent);
}

/* A message being written fills its tab, as in Meron. */
.compose-form {
  margin: 12px;
}
.compose-body {
  background: none;
}
.format-bar {
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-color);
}
.format-bar separator {
  margin: 6px 4px;
}

/* The kanban board: light columns on the bright view surface, threads as
   white cards inside them, as in Meron. */
.board {
  background-color: var(--view-bg-color);
}
.board-title {
  padding: 10px 16px 4px;
}
.board-tile {
  -gtk-icon-size: 20px;
  padding: 8px;
  border-radius: 10px;
  background-color: var(--window-bg-color);
}
.board-columns {
  padding: 10px 16px 16px;
}
.kanban-column {
  background-color: var(--window-bg-color);
  border-radius: 16px;
}
.kanban-head {
  padding: 10px 10px 6px 14px;
}
.kanban-list {
  background: none;
  padding: 4px 8px 8px;
}
.kanban-list > row {
  background-color: var(--card-bg-color);
  box-shadow: 0 0 0 1px var(--card-shade-color), 0 1px 3px var(--card-shade-color);
  border-radius: 12px;
  padding: 10px 12px;
  margin-bottom: 8px;
}
.kanban-list > row:selected {
  background-color: color-mix(in srgb, var(--accent-bg-color) 16%, var(--card-bg-color));
  color: inherit;
}
.menu-stepper {
  padding: 0 0 0 34px;
  min-width: 260px;
}
.filter-on {
  color: var(--accent-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 16%, transparent);
}
/* The search field leaves room at its end for the options icon over it. */
entry.with-options {
  padding-right: 30px;
}
.search-options-button {
  margin-right: 2px;
  min-width: 26px;
  min-height: 26px;
  padding: 0;
}
.search-options {
  margin: 6px;
  min-width: 380px;
}
/* A column being dragged, and where it will land. */
.kanban-column.dragging {
  opacity: 0.4;
}
.kanban-column:drop(active) {
  box-shadow: none;
}
.kanban-column.drop-here {
  box-shadow: inset 0 0 0 2px var(--accent-bg-color);
}
.kanban-list > row.dragging {
  opacity: 0.4;
}
.kanban-column.drop-before {
  box-shadow: inset 3px 0 0 var(--accent-bg-color);
}
.kanban-column.drop-after {
  box-shadow: inset -3px 0 0 var(--accent-bg-color);
}
.kanban-add {
  min-width: 56px;
  border-radius: 16px;
  border: 2px dashed color-mix(in srgb, currentColor 15%, transparent);
}

.sender {
  color: var(--accent-color);
  font-weight: bold;
}

/* The side panel: Contacts, the calendar or Tasks, as in Meron. */
.panel-title {
  margin-left: 6px;
}
.panel-search {
  margin: 6px 12px;
}
.mini-calendar {
  margin: 6px 12px 12px;
}
.agenda {
  padding-bottom: 12px;
}
.agenda-day {
  padding: 12px 16px 4px;
}
.agenda-row {
  padding: 4px 16px;
}
button.agenda-row {
  border-radius: 0;
  font-weight: normal;
}
.panel-choice {
  margin: 0 12px 6px;
}
.calendar-choice {
  padding: 4px 6px;
}
.task-list {
  background: none;
  padding: 0 6px;
}
.task-list > row {
  border-radius: 10px;
  padding: 6px 8px;
}
.task-delete {
  min-width: 26px;
  min-height: 26px;
  padding: 0;
  background-color: var(--view-bg-color);
  box-shadow: 0 1px 2px alpha(black, 0.15);
  opacity: 0;
}
.task-list > row:hover .task-delete,
.task-delete:focus-visible {
  opacity: 1;
}
.task-delete:hover {
  color: var(--destructive-color);
}
/* A task open for editing, as in Meron: shaded, its delete always shown. */
.task-list > row.editing {
  background-color: alpha(currentColor, 0.06);
}
.task-list > row.editing .task-delete {
  opacity: 1;
  color: var(--destructive-color);
}
.task-editor entry.task-title {
  min-height: 0;
  padding: 2px 0;
  background: none;
  outline: none;
  box-shadow: none;
}
.task-editor textview.task-notes,
.task-editor textview.task-notes > text {
  background: none;
  font-size: smaller;
}
.task-editor .task-notes {
  opacity: 0.8;
}
.task-notes-scroll scrollbar.vertical slider {
  min-height: 12px;
}
.task-due {
  border-radius: 8px;
  padding: 0 2px 0 8px;
  box-shadow: inset 0 0 0 1px var(--border-color);
}
.task-due entry {
  min-height: 0;
  background: none;
}
.task-due button {
  min-width: 24px;
  min-height: 24px;
  padding: 0 4px;
  font-weight: normal;
}
.task-due {
  font-size: 0.9em;
}
.task-due entry {
  padding: 0 2px;
}
.task-editor .task-done-button {
  min-height: 24px;
  padding: 0 8px;
}
.task-done label {
  text-decoration: line-through;
  opacity: 0.6;
}
.task-done-section {
  border-top: 1px solid var(--border-color);
}
.task-done-section > box > title {
  padding: 8px 14px;
}

/* The full calendar: a month grid on the bright view surface. */
.month {
  background-color: var(--view-bg-color);
}
.month-weekdays > label {
  padding: 6px 8px;
}
.month-grid {
  border-top: 1px solid var(--border-color);
}
.month-cell {
  border-right: 1px solid var(--border-color);
  border-bottom: 1px solid var(--border-color);
  padding: 4px 6px;
}
.month-other {
  opacity: 0.45;
}
.month-day {
  font-weight: bold;
  padding: 1px 7px;
  border-radius: 999px;
}
.month-day.today {
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
}
.event-chip {
  font-size: 0.85em;
  padding: 1px 6px;
  border-radius: 6px;
  background-color: color-mix(in srgb, var(--accent-bg-color) 18%, transparent);
}
button.event-chip {
  font-weight: normal;
  min-height: 0;
}
button.event-chip:hover {
  background-color: color-mix(in srgb, var(--accent-bg-color) 32%, transparent);
}
button.event-chip.more-chip {
  background: none;
}
.event-chip.task-chip {
  background: none;
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent-bg-color) 40%, transparent);
}

/* Tells of a new release, below the header bar. */
.update-banner {
  padding: 3px 6px;
  background-color: color-mix(in srgb, var(--accent-bg-color) 16%, transparent);
}

/* A mail conversation, as in Meron: chat bubbles, the other side on the
   left and yours on the right, and the quick reply below. */
.conversation-head {
  margin-bottom: 4px;
}
/* The actions float over the conversation's top, as in Meron: opaque
   pills over a veil fading into the messages, which scroll on under them.
   The reply floats over the end, over the veil mirrored. */
/* Its room under the actions is the column's own margin (reader.rs). */
.conversation.under-toolbar {
  margin-top: 0;
  margin-bottom: 0;
}
.toolbar-pill {
  margin: 12px 20px 0 12px;
  padding: 4px;
  border-radius: 999px;
  background-color: var(--window-bg-color);
  box-shadow: 0 0 0 1px var(--border-color), 0 2px 8px var(--shade-color);
}
/* Fading to the same color, see-through: towards "transparent", which is
   black, the veil would darken on its way. */
.toolbar-veil {
  min-height: 64px;
  margin-right: 12px;
  background-image: linear-gradient(to bottom,
    alpha(var(--window-bg-color), 0.75) 50%,
    alpha(var(--window-bg-color), 0));
}
.reply-band {
  padding: 8px 12px 14px;
  margin-right: 12px;
  background-image: linear-gradient(to bottom,
    alpha(var(--window-bg-color), 0) 12px,
    alpha(var(--window-bg-color), 0.8) 28px);
}
.seal,
.seal > button {
  min-width: 0;
  min-height: 0;
  padding: 2px;
}
.seal-details {
  padding: 6px;
}
.seal-strip {
  padding: 8px 10px;
  border-radius: 8px;
  background: alpha(currentColor, 0.06);
}
.seal-strip.danger {
  background: alpha(@error_bg_color, 0.14);
  color: @error_color;
}
.lock-notes {
  padding: 0 14px;
}
.day-separator {
  margin: 10px 0 2px;
}
.bubble {
  padding: 8px 14px 10px;
  border-radius: 18px;
  min-width: 160px;
}
.stacked .bubble {
  border-radius: 12px;
}
.stacked-line {
  padding: 8px 14px;
  border-radius: 12px;
  font-weight: normal;
}
.bubble-in {
  background-color: var(--card-bg-color);
  box-shadow: 0 0 0 1px var(--card-shade-color), 0 1px 3px var(--card-shade-color);
  border-bottom-left-radius: 6px;
}
.bubble-out {
  background-color: color-mix(in srgb, var(--accent-bg-color) 24%, var(--card-bg-color));
  border-bottom-right-radius: 6px;
}
.bubble-draft {
  border: 1px dashed var(--accent-color);
  border-bottom-right-radius: 6px;
}
.invite-card {
  border: 1px solid var(--border-color);
  border-radius: 9px;
  padding: 10px 12px;
  margin: 4px 0;
}
/* A long message's "… N more lines" and "Show less", and the "•••" over a
   quoted tail, as in Meron: small pills. */
.fold-button,
.quote-toggle {
  min-height: 0;
  padding: 1px 10px;
  border-radius: 999px;
  font-size: 0.8em;
  font-weight: 600;
}
.fold-button.floating {
  background-color: var(--window-bg-color);
  box-shadow: 0 0 0 1px var(--border-color), 0 2px 6px var(--shade-color);
}
.quote-toggle {
  min-width: 0;
  padding: 0 8px;
  letter-spacing: 1px;
}
/* Opaque, as it floats over the conversation: Adwaita's card color can be
   see-through (dark style), so it is laid over the window's own. */
.quick-reply {
  background-color: var(--window-bg-color);
  background-image: linear-gradient(var(--card-bg-color), var(--card-bg-color));
  box-shadow: 0 0 0 1px var(--card-shade-color), 0 2px 6px var(--card-shade-color);
  border-radius: 22px;
  padding: 4px;
}
/* The one message a reply answers, over its text. */
.reply-chosen {
  padding: 4px 4px 4px 12px;
}
/* A conversation's details, in a panel at its side, as in Meron. */
.details-side {
  border-left: 1px solid var(--border-color);
  background-color: var(--sidebar-bg-color);
}
.details-panel {
  margin: 18px 16px;
}
/* A person's "new message" shows while pointing at them, as in Meron. */
.person-row .on-hover {
  opacity: 0;
}
.person-row:hover .on-hover,
.person-row .on-hover:focus-visible {
  opacity: 1;
}
.person-row .copy-address {
  min-height: 0;
  min-width: 0;
  padding: 0 4px;
  -gtk-icon-size: 12px;
}
.you-badge {
  padding: 0 6px;
  border-radius: 999px;
  font-size: 0.7em;
  font-weight: 700;
  color: var(--accent-color);
  background-color: alpha(var(--accent-bg-color), 0.15);
}
.details-picture {
  padding: 0;
  border-radius: 8px;
}
/* Whom the reply goes to, small, against the send button. */
.quick-reply .recipients {
  min-height: 0;
  padding: 2px 8px;
  border-radius: 8px;
}
.quick-reply textview,
.quick-reply textview text {
  background: none;
}
/* A scrollbar is never shorter than its slider, and Adwaita's is taller
   than a line: shorter here, the box is one line high until it scrolls. */
.quick-reply scrollbar.vertical slider {
  min-height: 12px;
}

/* Chats on other services. */
.chat-heading {
  padding: 6px 8px 2px 12px;
}
.chat-heading .mailbox-title {
  padding: 4px 6px;
}
.chat-spaces {
  padding: 4px 14px 6px;
}
.chat-space {
  min-height: 24px;
  padding: 2px 12px;
  border-radius: 999px;
}
.chat-notice {
  margin: 0 14px;
  padding: 6px 0;
}
.chat-pane {
  background-color: var(--view-bg-color);
}
.chat-head {
  padding: 8px 14px;
  border-bottom: 1px solid var(--border-color);
}
.chat-search {
  padding: 4px 10px;
  border-bottom: 1px solid var(--border-color);
}
.chat-recording {
  padding: 4px 6px 4px 12px;
}
.chat-messages {
  padding: 8px 18px 14px;
}
.chat-row {
  margin-top: 2px;
}
.chat-row.first {
  margin-top: 10px;
}
.chat-found {
  background-color: color-mix(in srgb, var(--accent-bg-color) 22%, transparent);
  border-radius: 12px;
}
.chat-bubble {
  min-width: 0;
  padding: 7px 12px 6px;
}
.chat-sender,
.chat-thread {
  min-height: 0;
  padding: 1px 6px;
}
.chat-aside {
  font-style: italic;
}
.chat-quote {
  padding-left: 10px;
  border-left: 3px solid color-mix(in srgb, currentColor 30%, transparent);
}
.chat-code {
  padding: 8px 36px 8px 10px;
}
.chat-bubble scrolledwindow {
  background-color: color-mix(in srgb, currentColor 7%, transparent);
  border-radius: 8px;
}
.chat-copy {
  min-width: 24px;
  min-height: 24px;
  padding: 2px;
  margin: 4px;
}
.chat-quoted {
  padding: 4px 10px;
  border-radius: 6px;
  border-left: 3px solid var(--accent-bg-color);
  background-color: color-mix(in srgb, currentColor 5%, transparent);
  font-weight: normal;
}
.chat-picture {
  padding: 0;
  border-radius: 10px;
}
.chat-awaited {
  background-color: color-mix(in srgb, currentColor 8%, transparent);
}
.chat-file {
  font-weight: normal;
  padding: 8px 12px;
}
.chat-reaction {
  min-height: 0;
  padding: 1px 8px;
  border-radius: 999px;
  background-color: color-mix(in srgb, currentColor 8%, transparent);
  font-weight: normal;
}
.chat-reaction.mine,
.chat-emoji.mine {
  background-color: color-mix(in srgb, var(--accent-bg-color) 26%, transparent);
}
.chat-emoji {
  min-width: 26px;
  padding: 2px 4px;
  font-size: 1.15em;
}
.chat-gap {
  margin: 10px 0;
}
.chat-foot {
  padding: 14px 18px;
}
.chat-composer {
  padding: 6px 14px 14px;
}

/* Files going out with a message, each a chip to take out again. */
.attaching {
  margin: 0 4px;
}
.quick-reply .attaching {
  margin: 4px 6px 0;
}
.attachment-chip {
  background-color: color-mix(in srgb, currentColor 7%, transparent);
  border-radius: 999px;
  padding: 2px 2px 2px 10px;
}
.attachment-chip button {
  min-width: 24px;
  min-height: 24px;
  padding: 0;
}

/* Settings dialog sidebar, matching Meron's Settings navigation rail. */
.settings-search {
  margin: 8px 10px 4px;
}
.settings-sidebar {
  padding: 4px 10px 14px;
}
.settings-nav-item {
  min-height: 34px;
  padding: 5px 10px;
  border-radius: 10px;
  font-weight: 500;
}
.settings-nav-item.active {
  background-color: color-mix(in srgb, var(--accent-bg-color) 14%, transparent);
  color: var(--accent-color);
  font-weight: 600;
}
.settings-group-header {
  margin-top: 14px;
  margin-bottom: 2px;
  padding: 0 4px 0 10px;
}
.settings-group-add {
  min-width: 24px;
  min-height: 24px;
  padding: 0;
}
.settings-empty-hint {
  padding: 2px 10px 4px;
}
"#;

pub fn load() {
    // The app's own icons, such as the search options' sliders, which
    // GNOME's icon theme has no match for, and Meron's app icon, which isn't
    // installed when run from a build.
    if let Some(display) = gtk::gdk::Display::default() {
        let theme = gtk::IconTheme::for_display(&display);
        theme.add_resource_path("/jp/nonbili/meron/icons");
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
