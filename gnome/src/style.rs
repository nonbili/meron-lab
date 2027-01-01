//! The few style touches on top of libadwaita. Colors come only from
//! libadwaita's variables, so the desktop's accent, light/dark mode and high
//! contrast all carry through.

const CSS: &str = r#"
/* The window's frame, as in Meron: the title bar and the strip of icons in
   one color, and what is open as a surface with round corners lying on it. */
.window-frame {
  background-color: var(--sidebar-bg-color);
  color: var(--sidebar-fg-color);
}
.window-frame:backdrop {
  background-color: var(--sidebar-backdrop-color);
}
/* Low, about Meron's 40 px. */
.title-bar {
  min-height: 42px;
  background: none;
  box-shadow: none;
}
.title-bar > windowhandle > box {
  padding: 0 6px 0 0;
}
.title-bar button.flat:not(.search-options-button) {
  min-width: 32px;
  min-height: 32px;
  padding: 0;
}
.title-bar entry {
  min-height: 32px;
}
/* Centered over the strip's tiles. */
.title-logo {
  margin: 0 8px 0 15px;
}
.surface {
  margin: 0 4px 4px 0;
  border-radius: 12px;
  background-color: var(--window-bg-color);
  color: var(--window-fg-color);
  box-shadow: 0 0 20px alpha(black, 0.11);
}

/* The strip: Compose on top, then a round tile per mailbox with its unread
   count as a badge. */
.rail {
  min-width: 60px;
  padding: 5px 0 10px;
}
.compose {
  min-width: 36px;
  min-height: 36px;
  padding: 0;
}
.rail-divider {
  min-width: 32px;
  margin: 6px 0;
}
.rail-list {
  background: none;
}
.rail-list > row,
.rail-button {
  min-height: 0;
  padding: 6px 0;
  border-radius: 12px;
}
.rail-list > row,
.rail-list > row:hover,
.rail-list > row:selected,
.rail-button,
.rail-button:hover,
.rail-button:checked {
  background: none;
  box-shadow: none;
  color: inherit;
}
/* An icon being dragged, and the line where it would land. */
.rail-list > row.dragging {
  opacity: 0.4;
}
.rail-scroll:drop(active) {
  box-shadow: none;
}
.rail-list > row.drop-before,
.rail-list > row.drop-after {
  border-radius: 0;
  box-shadow: inset 0 2px var(--accent-bg-color);
}
.rail-list > row.drop-after {
  box-shadow: inset 0 -2px var(--accent-bg-color);
}
.rail-tile {
  border-radius: 20px;
  color: color-mix(in srgb, currentColor 65%, transparent);
  background-color: color-mix(in srgb, currentColor 10%, transparent);
  transition: border-radius 200ms ease-out, background-color 200ms ease-out;
}
.rail-tile avatar,
.rail-tile avatar > image {
  border-radius: 0;
}
/* Pictures and initials are dimmed until hovered or open, as in Meron. */
.rail-tile avatar {
  opacity: 0.75;
  transition: opacity 200ms ease-out;
}
.rail-list > row:hover .rail-tile avatar,
.rail-list > row:selected .rail-tile avatar {
  opacity: 1;
}
/* Nothing comes from it: it is paused, or has to be signed in to again. */
.rail-list > row .rail-tile.away avatar {
  opacity: 0.4;
  filter: grayscale(1);
}
/* Nor does the color of the open tile show through. */
.rail-list > row:selected .rail-tile.away {
  background-color: color-mix(in srgb, currentColor 10%, transparent);
  color: inherit;
}
.rail-list > row:hover .rail-tile,
.rail-button:hover .rail-tile {
  border-radius: 16px;
  color: inherit;
  background-color: color-mix(in srgb, currentColor 20%, transparent);
}
/* The open view (mail, an account, the board or the calendar) is the one
   highlighted tile, with a bar at the window's edge. */
.rail-list > row:selected .rail-tile,
.rail-button:checked .rail-tile {
  border-radius: 16px;
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
}
.rail-bar {
  min-width: 4px;
  min-height: 0;
  border-radius: 0 4px 4px 0;
  background-color: var(--accent-bg-color);
  transition: min-height 200ms ease-out;
}
.rail-list > row:hover .rail-bar,
.rail-button:hover .rail-bar {
  min-height: 20px;
}
.rail-list > row:selected .rail-bar,
.rail-button:checked .rail-bar {
  min-height: 32px;
}
/* On the tile's corner, set apart from it by a ring of the frame's color. */
.rail-badge {
  font-size: 0.7em;
  font-weight: bold;
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
  border-radius: 999px;
  padding: 1px 5px;
  min-width: 8px;
  box-shadow: 0 0 0 2px var(--sidebar-bg-color);
  transform: translate(4px, -4px);
}
/* On the corner below, why nothing comes from an account. */
.rail-mark {
  min-width: 18px;
  min-height: 18px;
  border-radius: 999px;
  color: alpha(white, 0.9);
  box-shadow: 0 0 0 2px var(--sidebar-bg-color);
  transform: translate(4px, 4px);
}
.rail-mark.paused {
  background-color: alpha(black, 0.6);
}
.rail-mark.signed-out {
  background-color: #d97706;
}
/* A chat service's, as large as its ring leaves it. */
.rail-mark.service {
  min-width: 16px;
  min-height: 16px;
  color: inherit;
  background-color: var(--sidebar-bg-color);
}
.rail-mark.at-start {
  transform: translate(-4px, 4px);
}

/* The row at the top of a pane: what is shown there, and what can be done
   with it. One height in every view, so their lines meet. */
.pane-head {
  min-height: 48px;
  border-bottom: 1px solid var(--border-color);
  background-color: var(--view-bg-color);
}
.mailbox-title {
  margin: 0 8px;
}

/* Threads sit on the bright view surface. Chats have roomy rounded rows; a
   mailbox's are as on the board (see .mailbox-list). */
.thread-pane {
  background-color: var(--view-bg-color);
}
/* On the list's edge to the conversation (see resizable in main.rs). */
.list-shadow {
  background-image: linear-gradient(to left, alpha(black, 0.045), transparent);
}
.list-shadow:dir(rtl) {
  background-image: linear-gradient(to right, alpha(black, 0.045), transparent);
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

/* The one whose menu is open looks as under the pointer, as in Meron. */
row.menu-open:not(:selected):not(.picked) {
  background-color: color-mix(in srgb, currentColor 7%, transparent);
}

/* An account's color along the edge of its rows in lists that mix accounts,
   out in the row's padding, as in Meron. */
.account-bar {
  transform: translateX(-10px);
}

.reaction {
  padding: 1px 8px;
  border-radius: 999px;
  background: alpha(currentColor, 0.08);
}

/* Read rows are toned down and unread ones semibold, as in Meron. In the dark
   style, see DARK_CSS. */
.unread {
  font-weight: 600;
}
.read {
  opacity: 0.85;
}
/* Lists are set smaller than the system's font, as in Meron, but follow it. */
.row-name,
.column-name {
  font-size: 0.9em;
}
.row-line {
  font-size: 0.85em;
}
.in-tasks {
  color: var(--accent-color);
}
.star {
  color: #e5a50a;
}
.row-files {
  font-size: 0.75em;
  margin-top: 2px;
}
.row-file {
  border: 1px solid var(--border-color);
  border-radius: 999px;
  padding: 1px 8px;
}
.row-file image {
  color: var(--accent-color);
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
/* What a menu offers: closer together than buttons are. */
.menu-list > contents {
  padding: 6px 0;
}
/* On the pages, which are cut off at their edges. */
.menu-list > contents > scrolledwindow > viewport > box,
.menu-list > contents > box {
  padding: 0 6px;
}
.menu-list button.flat {
  min-height: 22px;
  padding: 5px 10px;
  font-weight: normal;
}
/* This has a weight of its own. */
.menu-list button.flat buttoncontent label {
  font-weight: normal;
}
.menu-list button.flat.chat-emoji {
  padding: 2px 4px;
}
/* What it holds is open beside the menu. */
.menu-list button.flat.opened {
  background-color: color-mix(in srgb, currentColor 7%, transparent);
}
/* What a line of it unfolds, as roomy as its own lines. */
.menu-choices {
  background: none;
}
.menu-choices > row {
  min-height: 22px;
  padding: 6px 10px;
  border-radius: 9px;
}
.menu-list button.flat.danger {
  color: var(--error-color);
}
.menu-list separator.horizontal {
  margin: 5px 0;
}
/* Folders to pick from: out to the edges of what they are in, where the
   scrollbar belongs. */
popover > contents .folder-scroll {
  /* More than the margins take off: none reports a width below nothing. */
  min-width: 40px;
  margin-left: -8px;
  margin-right: -8px;
}
.menu-list > contents .folder-scroll {
  margin-left: -6px;
  margin-right: -6px;
}
/* Pictures, on dark whatever the style. */
.gallery {
  --headerbar-bg-color: transparent;
  --headerbar-fg-color: #fff;
  background: #1c1c1f;
  color: #fff;
}
.gallery-turn {
  margin: 12px;
}
.gallery-caption {
  padding: 8px 18px 12px;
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
  background-color: var(--view-bg-color);
}
.compose-fields {
  padding: 4px 16px;
  border-bottom: 1px solid var(--border-color);
}
.compose-field {
  min-height: 38px;
}
.compose-field:not(:last-child) {
  border-bottom: 1px solid color-mix(in srgb, var(--border-color) 55%, transparent);
}
.compose-field > label {
  min-height: 38px;
}
/* A field of an event's guests, in a list's row. */
.guest-field {
  padding: 8px 12px 4px;
}
.guest-field > label {
  min-height: 0;
}
/* The name of the field being filled in tells which it is, not a ring. */
.compose-field entry,
.compose-field entry:focus-within {
  background: none;
  outline: none;
  box-shadow: none;
  padding: 0;
}
.compose-field:focus-within > label {
  color: var(--accent-color);
  opacity: 1;
}
.compose-from > button {
  background: none;
  box-shadow: none;
  padding: 0 6px;
  margin: 0 -6px;
  font-weight: normal;
}
.compose-from > button:hover {
  background-color: color-mix(in srgb, currentColor 7%, transparent);
}
.compose-copies,
.compose-copies:checked {
  min-height: 26px;
  padding: 0 8px;
  background: none;
  color: var(--accent-color);
  font-size: smaller;
}
.compose-copies {
  margin: 6px 0;
}
.recipient-chips {
  padding: 6px 0;
}
.recipient-chips > entry {
  min-height: 26px;
}
.recipient-chip {
  min-height: 24px;
  padding: 0 2px 0 10px;
  border: 1px solid var(--border-color);
  border-radius: 999px;
  background-color: color-mix(in srgb, currentColor 6%, transparent);
}
.recipient-chip:dir(rtl) {
  padding: 0 10px 0 2px;
}
.recipient-chip.invalid {
  color: var(--error-color);
  border-color: color-mix(in srgb, var(--error-color) 50%, transparent);
  background-color: color-mix(in srgb, var(--error-color) 10%, transparent);
}
.recipient-chip.picked {
  border-color: var(--accent-bg-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 25%, transparent);
}
.recipient-chip.dragging {
  opacity: 0.4;
}
.compose-field scrolledwindow:drop(active) {
  box-shadow: none;
}
.compose-field scrolledwindow.drop-here {
  border-radius: 6px;
  background-color: color-mix(in srgb, var(--accent-bg-color) 8%, transparent);
}
/* Where a dragged chip would land, in the gap between two. */
.recipient-chip.drop-before:dir(ltr),
.recipient-chip.drop-after:dir(rtl) {
  box-shadow: -3px 0 var(--accent-bg-color);
}
.recipient-chip.drop-after:dir(ltr),
.recipient-chip.drop-before:dir(rtl) {
  box-shadow: 3px 0 var(--accent-bg-color);
}
.recipient-chip > button {
  -gtk-icon-size: 12px;
  min-width: 20px;
  min-height: 20px;
  padding: 0;
}
.compose-copies:hover {
  background-color: color-mix(in srgb, currentColor 10%, transparent);
}
.compose-actions > revealer > box {
  padding: 6px 10px;
}
/* The two halves of Send, told apart by a thin line. */
.compose-send > button:dir(ltr):not(:last-child),
.compose-send > menubutton > button:dir(rtl) {
  border-top-right-radius: 0;
  border-bottom-right-radius: 0;
}
.compose-send > button:dir(rtl):not(:last-child),
.compose-send > menubutton > button:dir(ltr) {
  border-top-left-radius: 0;
  border-bottom-left-radius: 0;
}
.compose-send > menubutton > button {
  min-width: 18px;
  padding: 0 6px;
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
}
.compose-send > menubutton > button:hover,
.compose-send > menubutton > button:checked {
  background-color: color-mix(in srgb, var(--accent-bg-color) 88%, var(--accent-fg-color));
}
.compose-send > menubutton > button:dir(ltr) {
  border-left: 1px solid color-mix(in srgb, var(--accent-fg-color) 30%, transparent);
}
.compose-send > menubutton > button:dir(rtl) {
  border-right: 1px solid color-mix(in srgb, var(--accent-fg-color) 30%, transparent);
}
.compose-body {
  background: none;
}
.format-bar {
  padding: 4px 8px;
  border-bottom: 1px solid var(--border-color);
}
.format-bar separator {
  margin: 8px 4px;
}
/* The H is a letter, but as wide as the icons beside it. */
.format-bar > button.text-button {
  min-width: 24px;
  padding-left: 5px;
  padding-right: 5px;
}

/* The kanban board: light, outlined columns on the bright view surface,
   threads as white cards inside them, as in Meron. */
.board {
  background-color: var(--window-bg-color);
}
.board-title,
.calendar-head {
  padding: 0 12px 0 16px;
}
.board-tile {
  -gtk-icon-size: 16px;
  min-width: 30px;
  min-height: 30px;
  border-radius: 8px;
  border: 1px solid color-mix(in srgb, var(--accent-bg-color) 20%, transparent);
  color: var(--accent-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 10%, transparent);
}
.board-tile-picture avatar,
.board-tile-picture avatar > image {
  border-radius: 8px;
}
/* The filters, one choice in a shared trough. */
.board-filters {
  padding: 2px;
  border-radius: 9px;
  background-color: color-mix(in srgb, currentColor 9%, transparent);
}
.board-filters > button {
  min-height: 28px;
  padding: 0 11px;
  border-radius: 7px;
  font-weight: normal;
  color: color-mix(in srgb, currentColor 65%, transparent);
}
/* This has a weight of its own. */
.board-filters > button buttoncontent label {
  font-weight: normal;
}
.board-filters > button:checked {
  color: var(--accent-color);
  background-color: var(--card-bg-color);
  box-shadow: 0 1px 2px alpha(black, 0.2);
}
.board-columns {
  padding: 8px;
}
.kanban-column {
  background-color: var(--view-bg-color);
  border: 1px solid var(--border-color);
  border-radius: 9px;
}
.kanban-head {
  min-height: 46px;
  padding: 0 6px 0 12px;
  border-bottom: 1px solid var(--border-color);
}
/* Where the link under the pointer goes, over the page's corner. */
.link-address {
  padding: 3px 8px;
  font-size: smaller;
  color: var(--popover-fg-color);
  /* Apart from the page, which is often as white as a popover. */
  background-color: color-mix(in srgb, var(--popover-fg-color) 12%, var(--popover-bg-color));
  border: 1px solid var(--border-color);
  border-width: 1px 1px 0 0;
  border-top-right-radius: 6px;
}
.link-address:dir(rtl) {
  border-width: 1px 0 0 1px;
  border-radius: 6px 0 0 0;
}
.kanban-column.minimized .kanban-head {
  padding: 10px 0;
  border-bottom: none;
}
.kanban-column.minimized:hover {
  background-color: color-mix(in srgb, currentColor 5%, var(--view-bg-color));
}
.kanban-column.minimized:focus-visible {
  outline: 2px solid color-mix(in srgb, var(--accent-color) 50%, transparent);
  outline-offset: -2px;
}
/* Initials on the colors of Meron's avatars (see avatar.rs), each as dark as
   white letters need: 3 to 1 where it is lightest. */
.tint-0 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #828be0, #6366d4);
}
.tint-1 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #9a85d9, #7e5ace);
}
.tint-2 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #38a295, #248c80);
}
.tint-3 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #3da37e, #228e6a);
}
.tint-4 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #dc7281, #ce445c);
}
.tint-5 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #b18d32, #a9761f);
}
.tint-6 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #429bc3, #2187b5);
}
.tint-7 avatar:not(.image) {
  color: white;
  background-image: linear-gradient(to top right, #c374d0, #b147c2);
}
.kanban-list {
  background: none;
}
/* Rows as wide as their list, with a faint line between them. */
.mailbox-list {
  padding: 0;
}
.mailbox-list > row,
.kanban-list > row {
  margin-bottom: 0;
  border-radius: 0;
  border-bottom: 1px solid color-mix(in srgb, var(--border-color) 50%, transparent);
  padding: 10px 12px;
}
.kanban-list > row:selected {
  background-color: color-mix(in srgb, var(--accent-bg-color) 16%, transparent);
  color: inherit;
}
/* The bar in an account's color stands at the list's edge. */
.mailbox-list .account-bar,
.kanban-list .account-bar {
  transform: translateX(-12px);
}
.kanban-head .rail-mark.service {
  min-width: 14px;
  min-height: 14px;
  background-color: var(--view-bg-color);
  box-shadow: 0 0 0 2px var(--view-bg-color);
}
.menu-stepper {
  padding: 0 0 0 36px;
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
/* Quiet until it is used, then as bright as the lists. */
.title-bar entry.with-options {
  background-color: color-mix(in srgb, currentColor 6%, transparent);
}
.title-bar entry.with-options:focus-within {
  background-color: var(--view-bg-color);
}
.search-options-button > button {
  opacity: 0.55;
}
.search-options-button > button:hover,
.search-options-button > button:checked,
.search-options-button > button:focus-visible,
entry.with-options:focus-within + .search-options-button > button {
  opacity: 1;
}
/* The column the board's search is limited to. */
.search-chip {
  margin: 0 6px 0 2px;
  padding: 0 2px 0 4px;
  min-height: 22px;
  border-radius: 6px;
  font-size: 0.9em;
  font-weight: 600;
  color: var(--accent-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 12%, transparent);
}
.search-chip avatar {
  font-size: 7px;
}
.title-bar .search-chip > button.flat {
  -gtk-icon-size: 12px;
  min-width: 18px;
  min-height: 18px;
  border-radius: 4px;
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
/* A web page's profile: its color along the head and in its icon. */
.profile-red {
  --profile-color: #e01b24;
}
.profile-orange {
  --profile-color: #e66100;
}
.profile-amber {
  --profile-color: #d9a400;
}
.profile-green {
  --profile-color: #2ec27e;
}
.profile-teal {
  --profile-color: #12a5a5;
}
.profile-blue {
  --profile-color: #3584e4;
}
.profile-violet {
  --profile-color: #9141ac;
}
.profile-pink {
  --profile-color: #d6409f;
}
.kanban-column.with-profile > .kanban-head {
  box-shadow: inset 0 3px var(--profile-color);
}
.profile-icon {
  color: var(--profile-color);
}
.profile-choice {
  min-width: 28px;
  min-height: 28px;
  padding: 0;
}
.profile-choice.swatch {
  min-width: 22px;
  min-height: 22px;
  margin: 3px;
  background: var(--profile-color);
}
.profile-choice.swatch:checked {
  outline: 2px solid var(--profile-color);
  outline-offset: 2px;
}
/* A column being dragged, where it will land. */
.kanban-column.dragging {
  opacity: 0.5;
}
.board-columns:drop(active),
.kanban-column:drop(active) {
  box-shadow: none;
}
/* Over its cards, not behind them. */
.kanban-column.drop-here {
  outline: 2px solid var(--accent-bg-color);
  outline-offset: -2px;
}
.kanban-list > row.dragging {
  opacity: 0.4;
}
/* The button's room is around the name, which stays where it was. */
.column-title {
  margin: 0 -8px;
}
.column-title > button {
  padding: 0 8px;
  min-height: 32px;
}
.kanban-add {
  min-width: 44px;
  border-radius: 9px;
  border: 1px dashed color-mix(in srgb, currentColor 15%, transparent);
}

.sender {
  color: var(--accent-color);
  font-weight: bold;
}

/* The side panel: Contacts, the calendar or Tasks, as in Meron. */
.side-panel {
  background-color: var(--view-bg-color);
  border-left: 1px solid var(--border-color);
}
.side-panel headerbar {
  min-height: 48px;
  background: none;
  border-bottom: 1px solid var(--border-color);
  box-shadow: none;
}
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
.calendar-list {
  padding: 6px;
}
.calendar-account {
  padding: 8px 6px 2px;
}
.task-list {
  background: none;
  padding: 0 6px;
}
.task-list > row {
  border-radius: 10px;
  padding: 6px 8px;
}
/* Small, so dimmed less than other text, to about Meron's strength. More so
   still where high contrast is asked for. */
.task-brief {
  opacity: calc(var(--dim-opacity) + 15%);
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
/* The mail a task is about. */
.task-mail {
  min-height: 0;
  margin-top: 4px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 0.8em;
  font-weight: normal;
}
.contacts-list > row {
  padding: 8px;
  margin-bottom: 2px;
}
.contact-back {
  margin: 6px 6px 0;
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
}
/* The day under the pointer is marked, not its whole week. */
.month-grid > grid:drop(active) {
  box-shadow: none;
}
.month-cell.drop-here {
  background-color: color-mix(in srgb, var(--accent-bg-color) 12%, transparent);
  box-shadow: inset 0 0 0 2px var(--accent-bg-color);
}
.month-other {
  background-color: color-mix(in srgb, currentColor 3%, transparent);
}
.month-head {
  padding: 4px 6px 0;
}
.month-other-day {
  opacity: 0.45;
}
.month-day {
  font-weight: bold;
  padding: 1px 7px;
  border-radius: 999px;
}
.month-day.picked {
  color: var(--accent-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 15%, transparent);
}
.month-day.today {
  color: var(--accent-fg-color);
  background-color: var(--accent-bg-color);
}
/* An event is drawn in its calendar's colour, which a class made for the
   colour sets, or the accent for this computer's own. */
.event-dot {
  color: var(--calendar-color, var(--accent-bg-color));
}
button.event-chip {
  font-size: 0.85em;
  font-weight: normal;
  min-height: 0;
  padding: 1px 6px;
  border-radius: 0;
}
/* Square and up to the edge where the event goes on in another week. */
button.event-chip.starts {
  margin-left: 4px;
  border-top-left-radius: 6px;
  border-bottom-left-radius: 6px;
}
button.event-chip.ends {
  margin-right: 5px;
  border-top-right-radius: 6px;
  border-bottom-right-radius: 6px;
}
button.event-chip.filled {
  background-color: color-mix(in srgb, var(--calendar-color, var(--accent-bg-color)) 24%, transparent);
}
button.event-chip.filled:hover {
  background-color: color-mix(in srgb, var(--calendar-color, var(--accent-bg-color)) 38%, transparent);
}
button.event-chip.filled.starts {
  box-shadow: inset 3px 0 0 0 var(--calendar-color, var(--accent-bg-color));
}
button.event-chip.dragging {
  opacity: 0.4;
}
button.event-chip.task-chip {
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent-bg-color) 40%, transparent);
}

/* The week: its days' names, the whole-day events, and the hours. */
.week-name {
  padding: 4px 0;
}
.week-name > label:first-child {
  margin: 0 2px;
}
.week-all-day {
  border-bottom: 1px solid var(--border-color);
}
.week-all-day .month-cell {
  min-height: 27px;
  border-bottom: none;
}
.week-hour {
  padding-top: 2px;
}
button.event-chip.event-block {
  border-radius: 6px;
  padding: 2px 6px;
}
button.event-chip.event-block.filled {
  background-color: color-mix(in srgb, var(--calendar-color, var(--accent-bg-color)) 24%, var(--view-bg-color));
  box-shadow: inset 3px 0 0 0 var(--calendar-color, var(--accent-bg-color));
}
button.event-chip.event-block.filled:hover {
  background-color: color-mix(in srgb, var(--calendar-color, var(--accent-bg-color)) 38%, var(--view-bg-color));
}
.week-landing {
  padding: 2px 6px;
  border-radius: 6px;
  color: var(--accent-color);
  background-color: color-mix(in srgb, var(--accent-bg-color) 12%, var(--view-bg-color));
  box-shadow: inset 0 0 0 2px var(--accent-bg-color);
}

/* Tells of a new release, below the title bar. */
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
/* Names a thread in the conversation with a person, and opens it. */
.person-thread {
  min-height: 0;
  padding: 3px 10px;
  border-radius: 999px;
}
.bubble {
  padding: 8px 14px 10px;
  border-radius: 16px;
  min-width: 160px;
}
/* One letter over the other, whoever wrote them. */
.stacked .bubble {
  border-radius: 12px;
}
.stacked .bubble-out {
  background-color: var(--card-bg-color);
}
.stacked .bubble-draft {
  background: none;
}
/* Whom a message is from and to, after its sender's name. */
.addressed,
.addressed > button {
  min-width: 20px;
  min-height: 20px;
  padding: 0;
}
.addressed > button:checked image {
  -gtk-icon-transform: rotate(180deg);
}
.address {
  min-height: 0;
  padding: 4px 8px;
  border-radius: 6px;
  font-weight: normal;
  background-color: color-mix(in srgb, var(--accent-bg-color) 10%, transparent);
}
.address image {
  opacity: 0;
}
.address:hover image,
.address:focus-visible image {
  opacity: 0.75;
}
.address-contact {
  -gtk-icon-size: 12px;
}
.address-contact image {
  opacity: 0.55;
}
.address-contact:hover image,
.address-contact:focus-visible image {
  opacity: 1;
}
.stacked-head {
  margin: 0 -14px 4px;
  padding: 0 14px 8px;
  border-bottom: 1px solid color-mix(in srgb, var(--border-color) 50%, transparent);
}
.reaches-edge {
  margin-right: -14px;
}
.stacked-line {
  padding: 8px 14px;
  border-radius: 12px;
  font-weight: normal;
}
/* The tight corner is at the top, on the writer's side, as in Meron. */
/* Set off by a soft shadow: the outline, inside, is barely there, and next to
   your own bubbles' color not at all. */
.bubble-in,
.stacked .bubble-out {
  box-shadow: inset 0 0 0 1px alpha(var(--border-color), 0.4),
    0 2px 8px -2px var(--card-shade-color),
    0 1px 3px -1px alpha(var(--card-shade-color), 0.5);
}
.bubble-out {
  box-shadow: 0 2px 8px -2px var(--card-shade-color),
    0 1px 3px -1px alpha(var(--card-shade-color), 0.5);
}
.bubble-in {
  background-color: var(--card-bg-color);
  border-top-left-radius: 4px;
}
.bubble-out {
  background-color: color-mix(in srgb, var(--accent-bg-color) 24%, var(--card-bg-color));
  border-top-right-radius: 4px;
}
.bubble-draft {
  background-color: color-mix(in srgb, var(--accent-bg-color) 13%, var(--window-bg-color));
  border: 1px dashed color-mix(in srgb, var(--accent-color) 45%, transparent);
  border-top-right-radius: 4px;
}
/* What to do with a bubble's message, over its top edge, shown as it is
   wanted (mail_actions.rs). */
.bubble-actions {
  padding: 2px;
  border-radius: 999px;
  background-color: var(--window-bg-color);
  box-shadow: 0 0 0 1px alpha(var(--border-color), 0.5), 0 1px 3px var(--shade-color);
  opacity: 0;
  transition: opacity 150ms;
}
.bubble-actions.shown {
  opacity: 1;
}
.bubble-actions button {
  min-width: 24px;
  min-height: 24px;
  padding: 0;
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
  border-radius: 16px;
  padding: 8px;
}
.quick-reply:focus-within {
  box-shadow: 0 0 0 1px var(--accent-color), 0 2px 6px var(--card-shade-color);
}
/* Its scrollbar is at the box's edge. */
.reply-text {
  margin-right: -8px;
}
.quick-reply button {
  min-width: 32px;
  min-height: 32px;
}
.quick-reply .attachment-chip button {
  min-width: 24px;
  min-height: 24px;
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
.copy-address {
  min-height: 0;
  min-width: 0;
  padding: 4px;
  -gtk-icon-size: 12px;
}
.person-row .copy-address {
  padding: 0 4px;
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
.quick-reply button.recipients,
.quick-reply menubutton.recipients > button {
  min-height: 0;
  padding: 2px 8px;
  border-radius: 8px;
}
/* The buttons sit nearer the edge than the text does, as in Meron. */
.quick-reply .reply-bar {
  margin-bottom: -4px;
}
.quick-reply textview,
.quick-reply textview text {
  background: none;
}
/* A scrollbar is never shorter than its slider, and Adwaita's is taller
   than a line: shorter here, the box is one line high until it scrolls. */
.quick-reply scrollbar.vertical slider {
  min-height: 4px;
}

/* Chats on other services. */
.chat-heading {
  padding: 0 8px;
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
.chat-who {
  min-height: 38px;
}
.chat-pane .toolbar-veil {
  background-image: linear-gradient(to bottom,
    alpha(var(--view-bg-color), 0.75) 50%,
    alpha(var(--view-bg-color), 0));
}
.chat-pane .reply-band {
  background-image: linear-gradient(to bottom,
    alpha(var(--view-bg-color), 0) 12px,
    alpha(var(--view-bg-color), 0.8) 28px);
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
  margin-top: 8px;
}
.chat-found {
  background-color: color-mix(in srgb, var(--accent-bg-color) 22%, transparent);
  border-radius: 12px;
}
.chat-bubble {
  min-width: 0;
  padding: 7px 12px 6px;
}
/* Round all over in chats, as in Meron. */
.bubble.chat-bubble,
.bubble.chat-bubble:dir(rtl) {
  border-radius: 16px;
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
.chat-quoted-picture {
  border-radius: 4px;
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
.chat-none {
  padding: 14px 18px;
}
/* Opaque, as the box to write in is: they float over the messages. */
.chat-foot,
.chat-error {
  padding: 10px 14px;
  border-radius: 16px;
  background-color: var(--window-bg-color);
  background-image: linear-gradient(var(--card-bg-color), var(--card-bg-color));
  box-shadow: 0 0 0 1px var(--card-shade-color), 0 2px 6px var(--card-shade-color);
}
.chat-error {
  margin-bottom: 8px;
}

/* Where files being dragged can be dropped, over all that is there. */
.drop-area:drop(active) {
  box-shadow: none;
}
.drop-frame {
  margin: 8px;
  border: 2px dashed var(--accent-color);
  border-radius: 16px;
  background-color: color-mix(in srgb, var(--window-bg-color) 85%, transparent);
  color: var(--accent-color);
  font-weight: bold;
}
/* Files going out with a message, each a chip to take out again. */
.attaching {
  margin: 0 4px;
}
.compose-form .attaching {
  margin: 4px 16px 10px;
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

/* Add Account dialog, matching Meron's tabbed + provider-rail modal. */
.add-account-tabs {
  padding: 0 16px;
}
.add-account-tab {
  border-radius: 0;
  padding: 10px 12px;
  font-weight: 600;
  color: color-mix(in srgb, currentColor 65%, transparent);
  border-bottom: 2px solid transparent;
}
.add-account-tab:hover {
  color: inherit;
  background: none;
}
.add-account-tab.active {
  color: inherit;
  border-bottom-color: var(--accent-bg-color);
}
.add-account-rail {
  background-color: var(--sidebar-bg-color);
  padding: 12px 10px;
}
.add-account-rail-item {
  border-radius: 12px;
  padding: 7px 10px;
  font-weight: normal;
}
.add-account-rail-item.active {
  background-color: color-mix(in srgb, var(--accent-bg-color) 12%, transparent);
}
.add-account-rail-item.active .add-account-rail-title {
  color: var(--accent-color);
}
.add-account-rail-title {
  font-weight: 700;
}
.add-account-rail-icon {
  min-width: 28px;
  min-height: 28px;
  border-radius: 8px;
  background-color: var(--card-bg-color);
  box-shadow: inset 0 0 0 1px var(--border-color);
}
.add-account-pane {
  padding: 20px 24px;
}
.add-account-oauth-button {
  min-height: 44px;
  border-radius: 12px;
  font-weight: 600;
  background-color: var(--card-bg-color);
  box-shadow: 0 0 0 1px var(--border-color), 0 1px 2px var(--shade-color);
}
.add-account-oauth-button:hover {
  background-color: color-mix(in srgb, currentColor 5%, var(--card-bg-color));
}
.add-account-hint {
  padding: 10px 12px;
  border-radius: 12px;
  background-color: color-mix(in srgb, var(--accent-bg-color) 8%, transparent);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent-bg-color) 20%, transparent);
}
.add-account-inline-link {
  padding: 0;
  min-height: 0;
  font-weight: 600;
}
.add-account-disclosure {
  padding: 2px 4px;
  min-height: 0;
}
.add-account-error {
  padding: 10px 12px;
  border-radius: 12px;
  background-color: color-mix(in srgb, var(--error-bg-color) 14%, transparent);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--error-bg-color) 35%, transparent);
  color: var(--error-color);
}
.add-account-footer {
  padding: 12px 20px;
}

/* The same, the other way round, for a language written from right to left. */
entry.with-options:dir(rtl) {
  padding-right: 9px;
  padding-left: 30px;
}
.search-chip:dir(rtl) {
  margin: 0 2px 0 6px;
  padding: 0 4px 0 2px;
}
.search-options-button:dir(rtl) {
  margin-right: 0;
  margin-left: 2px;
}
.side-panel:dir(rtl),
.details-side:dir(rtl) {
  border-left: none;
  border-right: 1px solid var(--border-color);
}
.panel-title:dir(rtl) {
  margin-left: 0;
  margin-right: 6px;
}
.month-cell:dir(rtl) {
  border-right: none;
  border-left: 1px solid var(--border-color);
}
button.event-chip.starts:dir(rtl) {
  margin-left: 0;
  margin-right: 4px;
  border-radius: 0 6px 6px 0;
}
button.event-chip.ends:dir(rtl) {
  margin-right: 0;
  margin-left: 5px;
  border-radius: 6px 0 0 6px;
}
button.event-chip.starts.ends:dir(rtl) {
  margin-right: 4px;
  margin-left: 5px;
  border-radius: 6px;
}
button.event-chip.filled.starts:dir(rtl) {
  box-shadow: inset -3px 0 0 0 var(--calendar-color, var(--accent-bg-color));
}
.toolbar-veil:dir(rtl),
.reply-band:dir(rtl) {
  margin-right: 0;
  margin-left: 12px;
}
.bubble-in:dir(rtl) {
  border-top-left-radius: 16px;
  border-top-right-radius: 4px;
}
.bubble-out:dir(rtl),
.bubble-draft:dir(rtl) {
  border-top-right-radius: 16px;
  border-top-left-radius: 4px;
}
.reaches-edge:dir(rtl) {
  margin-right: 0;
  margin-left: -14px;
}
.reply-text:dir(rtl) {
  margin-right: 0;
  margin-left: -8px;
}
.mailbox-list .account-bar:dir(rtl),
.kanban-list .account-bar:dir(rtl) {
  transform: translateX(12px);
}
.stacked .bubble:dir(rtl) {
  border-radius: 12px;
}
.chat-quote:dir(rtl) {
  padding-left: 0;
  border-left: none;
  padding-right: 10px;
  border-right: 3px solid color-mix(in srgb, currentColor 30%, transparent);
}
.chat-quoted:dir(rtl) {
  border-left: none;
  border-right: 3px solid var(--accent-bg-color);
}
.title-bar > windowhandle > box:dir(rtl) {
  padding: 0 0 0 6px;
}
.title-logo:dir(rtl) {
  margin: 0 15px 0 8px;
}
.surface:dir(rtl) {
  margin: 0 0 4px 4px;
}
.rail-bar:dir(rtl) {
  border-radius: 4px 0 0 4px;
}
.rail-badge:dir(rtl) {
  transform: translate(-4px, -4px);
}
.rail-mark:dir(rtl) {
  transform: translate(-4px, 4px);
}
.rail-mark.at-start:dir(rtl) {
  transform: translate(4px, 4px);
}
.account-bar:dir(rtl) {
  transform: translateX(10px);
}
.menu-stepper:dir(rtl) {
  padding: 0 34px 0 0;
}
button.event-chip.event-block.filled:dir(rtl) {
  box-shadow: inset -3px 0 0 0 var(--calendar-color, var(--accent-bg-color));
}
.chat-code:dir(rtl) {
  padding: 8px 10px 8px 36px;
}
.toolbar-pill:dir(rtl) {
  margin: 12px 12px 0 20px;
}
"#;

/// Weight alone reads weakly on dark, so read rows step down to about the
/// strength of dimmed text there, as in Meron. By color, as an opacity would
/// fade the preview that follows a subject twice.
const DARK_CSS: &str = "
.read {
  opacity: 1;
  color: color-mix(in srgb, currentColor 60%, transparent);
}
";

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
        // GTK's own media queries for this are newer than what we support.
        let dark = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &display,
            &dark,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        let follow = move |style: &adw::StyleManager| {
            let on = style.is_dark() && !style.is_high_contrast();
            dark.load_from_string(if on { DARK_CSS } else { "" });
        };
        let style = adw::StyleManager::for_display(&display);
        follow(&style);
        style.connect_dark_notify(follow.clone());
        style.connect_high_contrast_notify(follow);
    }
}
