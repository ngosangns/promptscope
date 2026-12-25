# Promptscope window

How `apps/promptscope-gpui` is put together. It uses stock GPUI Kit widgets; this
page says which one does what, so a change does not grow a hand-made copy of one.

## Rules

- **Colours** come from the Kit theme. The palette, with one accent per app (plum here)
  and the same greys everywhere, lives in `ns-ui`'s `themes/gn-kit-theme.json` in `ns-gpui`. The app
  holds no colour literal. Accent-coloured text is `theme.link`: `theme.primary` is
  a fill, too dark to read as text in dark mode. A state is labelled with
  `ns_ui::soft_tag`, a tint of its colour, not a solid Kit tag.
- **No restyling wrappers.** A Kit component is used as it comes. A helper is
  only for putting several parts together (`views::empty`, `ui::breakdown`).
- **Smallest window is 640 × 480.** A label is shown whole or not as a label:
  nothing is clipped mid-word in a tab or a filter.

## Layout

| Part | Kit |
| --- | --- |
| Range picker, workspaces, library pages | `Sidebar` |
| Headline figures | `DescriptionList`, one column |
| Prompt components, agents, skills, MCP | `Progress` rows (`ui::breakdown`) |
| Session list | `List` |
| Source filter | `Button` with a dropdown menu |
| Session trail: tabs | `TabBar` (underline) with the filter button as suffix |
| Conversation | `Accordion` per turn |
| Context size | `AreaChart` |
| Tool time, Events, prompt tables | `DataTable` through `tables::table` |
| Notices | `Alert`, `Empty`, `Notification` |
| Loading | `Spinner` and `Skeleton` |

### One pane or two

- The workspace page splits overview and session list; under 600 pt of content it
  shows one of them behind a segmented switch (`NARROW_BELOW`).
- The session page keeps the list beside the session only while the session still
  fits its widest table: `views::LIST_WIDTH + tables::MIN_PANE` (818 pt of
  content, a window of about 1074 pt). Below that the session has the page, with
  Back and previous/next in the breadcrumb bar. `MIN_PANE` is computed from the
  Events columns, and a test holds the two together.
- At 640 pt the Events table scrolls sideways; the other tables fit.

## What is drawn by hand, and why

- `lanes.rs`: the timeline. Kit has no time-axis or Gantt component.
- `tables.rs`: the `DataTable` delegate. Kit asks the app to sort and has no
  column that takes the remaining width.
- `ui::breakdown`: labelled share bars built from `Progress`.
- `tray/macos.rs`: the menu bar item (AppKit).

## Checking a change

Build with `--features devtools` and drive the window over the dev socket
(`ns-dev promptscope help`). `mouse` moves, clicks, drags and wheels inside the
window, `tray-click` presses the status item, and `window` closes to the tray,
reopens, or takes the popover's key status. None of them moves the real pointer.
Screenshots in `docs/screenshots` come from made-up sessions under a neutral
`HOME`, never from a real library.
