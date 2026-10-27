---
version: alpha
name: Promptscope Workspace
description: Unified dark product UI for session-library browsing and prompt-cost analysis.
colors:
  background: "#080B10"
  panel: "#121924"
  editor: "#1C2636"
  raised: "#2A364A"
  hover: "#35445C"
  selected: "#31285A"
  border: "#53627A"
  text: "#F5F7FB"
  muted: "#A3AEC0"
  accent: "#C6B4FF"
  accent-hover: "#DDD4FF"
  accent-ink: "#140E22"
  success: "#5DDEA0"
  success-surface: "#143228"
  warning: "#FFD27A"
  warning-surface: "#3A2C12"
  danger: "#FF8D98"
  danger-surface: "#3D1D24"
typography:
  display: {fontFamily: ".ZedMono", fontSize: 20px, fontWeight: 600, lineHeight: 1.2, letterSpacing: 0em}
  pane-title: {fontFamily: ".ZedMono", fontSize: 13px, fontWeight: 600, lineHeight: 1.3, letterSpacing: 0em}
  body: {fontFamily: ".ZedMono", fontSize: 13px, fontWeight: 400, lineHeight: 1.45, letterSpacing: 0em}
  body-strong: {fontFamily: ".ZedMono", fontSize: 13px, fontWeight: 600, lineHeight: 1.35, letterSpacing: 0em}
  label: {fontFamily: ".ZedMono", fontSize: 11px, fontWeight: 600, lineHeight: 1.25, letterSpacing: 0.04em}
  meta: {fontFamily: ".ZedMono", fontSize: 11px, fontWeight: 400, lineHeight: 1.35, letterSpacing: 0em}
  metric: {fontFamily: ".ZedMono", fontSize: 24px, fontWeight: 600, lineHeight: 1.1, letterSpacing: 0em}
  data: {fontFamily: ".ZedMono", fontSize: 12px, fontWeight: 500, lineHeight: 1.35, letterSpacing: 0em}
rounded:
  none: 0px
  sm: 4px
  md: 6px
  lg: 8px
  full: 999px
spacing:
  hairline: 1px
  xs: 4px
  sm: 8px
  md: 12px
  lg: 16px
  xl: 24px
  xxl: 32px
components:
  window-chrome:
    backgroundColor: "{colors.background}"
    textColor: "{colors.text}"
    padding: 0px
  sidebar:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.none}"
    padding: 8px
  pane-header:
    backgroundColor: "{colors.editor}"
    textColor: "{colors.text}"
    rounded: "{rounded.none}"
    height: 44px
    padding: 12px
  overview-content:
    backgroundColor: "{colors.editor}"
    rounded: "{rounded.none}"
    padding: 16px
  session-index:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.none}"
    padding: 0px
  metric-card:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.text}"
    rounded: "{rounded.lg}"
    padding: 16px
  filter-control:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.md}"
    height: 32px
    padding: 8px
  agent-filter-chip:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.muted}"
    rounded: "{rounded.full}"
    height: 36px
    padding: 12px
  agent-filter-chip-selected:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-ink}"
    rounded: "{rounded.full}"
    height: 36px
    padding: 12px
  agent-filter-logo:
    width: 16px
    height: 16px
    rounded: "{rounded.sm}"
  session-row:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.text}"
    rounded: "{rounded.sm}"
    height: 32px
    padding: 8px
  session-row-selected:
    backgroundColor: "{colors.selected}"
    textColor: "{colors.text}"
    rounded: "{rounded.sm}"
    height: 32px
    padding: 8px
  section-heading:
    textColor: "{colors.muted}"
    typography: "{typography.label}"
    padding: 0px
---

# Promptscope Workspace

## Overview
A dark, technical workspace for answering two questions quickly: what is in the local session library, and what does the selected session spend on prompt context. The visual language is compact and calm, closer to a developer tool than a marketing dashboard.

This redesign covers the central overview and report surfaces and the workspace session index. When a workspace is selected, one detail surface exposes two panes: `Overview` for the aggregate content and `Sessions` for the session index, search, source filters, and virtualized list. It preserves the existing sidebar, status bar, session selection, search, source filtering, workspace filtering, virtualized loading, and report actions.

**Design read:** desktop developer-tool workspace for technical users, using precise One Dark surfaces, a single lavender accent, and a two-density information hierarchy.

**Dials:** `DESIGN_VARIANCE 3`, `MOTION_INTENSITY 2`, `VISUAL_DENSITY 7`. Low variance protects scanability; low motion fits an analytical tool; density is high in the index and moderate in the report.

## Colors
- `background` is the window canvas only. It should appear at the outer frame and status strip, not behind content cards.
- `panel` is the shared structural surface for the sidebar and session index. This is the strongest visual link between the two panes.
- `editor` is the report surface. It is one step lighter than `panel` so the selected session's analysis reads as the primary work area.
- `raised` is reserved for inputs, filter controls, and compact controls. Do not use it as a general card fill.
- `border` is a 1px structural divider, not a decorative outline around every block.
- `accent` is the only interaction accent. Use it for active navigation, primary action, pane title mark, selected filter, focus ring, and chart emphasis.
- `success`, `warning`, and `danger` are semantic status colors only. Keep them out of decorative charts unless the data represents that status.
- Maintain AA contrast for text and controls. Muted text is for metadata, never for primary labels or values.

## Typography
Use the shared `.ZedMono` buffer font through `ns_ui::MONO_FONT` for every app surface. This follows Zed's buffer-font pattern and adds no font dependency.

- Pane titles use `pane-title`, sentence case, and a 3px x 16px accent mark. Both pane headers use the same height, horizontal padding, baseline, and divider.
- Overview metric values use `metric` with tabular numerals where supported. Labels and explanatory text use `body` or `meta`; avoid all-caps except existing compact section labels.
- Session titles use `body-strong` and ellipsis. Source, model, path, and timestamps use `meta` or `data` when technical values need alignment.
- Prompt/token values, percentages, byte counts, and durations use `data` or tabular numerals.
- Keep labels sentence case. Reserve `label` letter spacing for section headings only.

## Layout

### Shared pane grammar
Every content wrapper must establish a visible inset before text, controls, metrics, or rows begin. Persistent pane roots use `size_full`, `flex_1`, and `min_h(0)`; nested split roots repeat the same contract.

1. Pane headers are `40px` and own the only boundary border for that header. The trailing rail is `40px` wide, following Zed's compact chrome density.
2. Overview and session-detail content use `16px` inset. Sessions search/filter/list controls use `12px` inset; session rows retain `8px` internal horizontal padding.
3. The action toolbar uses the same `16px` inset as the report body. No content may touch a pane border directly.
4. Scroll bodies inherit the pane inset and must not add a second wrapper border. Control bands own their bottom border; list content does not.
5. Parent stacks own vertical rhythm through `gap`; child components do not add compensating margins.

### Workspace detail panes
When a workspace is selected, the detail surface is a horizontal split with two persistent panes: `Overview` on the left and `Sessions` on the right. There is no workspace tab strip. `Overview` shows workspace KPIs and the prompt component, skill, and MCP breakdowns (top 8 plus `+k more`). `Sessions` owns the dense session index and its search, source filters, notices, and virtualized list.

When a session is selected, the session becomes the primary surface: the session list shrinks to about `30%` and the session detail takes about `70%`, with a `280px` minimum pane width. The workspace overview split starts around `42% / 58%`.

Selecting a workspace shows the Overview and Sessions panes. Selecting a session replaces the Overview pane with the session detail and keeps the list beside it; the workspace overview returns through Back or the breadcrumb. Entering a workspace clears the session selection. Below about 640px of editor width the window shows one pane at a time: the sidebar, then the workspace's Sessions or Overview (a two-segment toggle), then a session with a Back button. Filters, selection, and loading semantics are unchanged.

### Workspace overview pane
- Treat this as the primary analytical surface, not a collection of disconnected cards.
- Preserve the existing workspace path, two workspace KPIs, Components, Skill, and MCP sections.
- Use `metric-card` only for workspace totals. For charts, lists, and metadata prefer spacing plus a section heading; avoid nested card borders.

### Sessions pane
- Keep the index as the dense navigation surface beside the workspace overview. Use the workspace surface directly; do not add a separate decorative background behind the pane.
- With no selected session, the pane shows the full-width session list with header, search, workspace-scoped source counts, notices, and virtualized rows.
- With a selected session, keep the list on the left and the session detail on the right. Opening a session from another workspace switches the list to that workspace and scrolls to the highlighted row; Up and Down move between sessions.
- Search is pinned directly below the session list header. Source filters form a single horizontally scrolling row of chips beneath search. The active filter uses `selected` plus accent text or border; inactive filters remain quiet.
- Replace repeated full-width notice rows with one compact inline notice directly above the list when there is a scan/cache note. It must not push the list into an ambiguous empty area.
- Session rows are `48px` high with 8px horizontal inset, 8px icon/text gap, and no separator between every row. Hover uses `hover`; selection uses `selected` and a 2px accent edge.
- A row contains the source icon, a one-line title, and a meta line (last active, est. tokens, model). A title that is only an id or `Untitled` shows `Untitled session · <id>` dimmed. Markdown markers and emoji are stripped from titles everywhere. The title remains the primary scan target.
- Preserve `InfiniteList` and one scroll surface per active pane. Never wrap either pane in an additional nested `ScrollArea`.

### Session detail pane
- A Back button and an `Overview › workspace › session` breadcrumb sit above the list and detail. The window header names the workspace path, never the session; the session title is the page heading.
- Header first: title (markdown markers and emoji stripped), then one row of source, model, last-active, size, and turn chips with Reveal and Copy as icon buttons. Paths, ids, and byte counts sit in a collapsed `Details` block, middle-truncated with copy and reveal buttons.
- Then one inline summary line (events, tool calls, failed, compactions, peak prompt), then a tab bar: Conversation, Timeline, Context, Tool time, Events. The tab bar pins to the top of the pane once scrolled past the header, scrolls sideways when narrow, and ends with a `Filter` toggle that opens the turn, event-type, and failures-only controls. A first turn should be visible in the top half of a 900px window.
- Conversation groups events by turn. A turn header shows the prompt once; its events follow under role labels (User, Assistant, Tool call, Reasoning, Error) in restrained colours. Prose is not monospace-tinted; long turns fold behind `Show more`.
- Prompt breakdown tables follow the trajectory. Numbers are estimated tokens (bytes ÷ 4) in compact form with the exact value in a tooltip. Breakdown legends are aligned lists with a stacked bar, not donuts.

### Sidebar relationship
The existing left navigation sidebar remains the global scope selector. Its active workspace/overview treatment must use the same `selected` surface and accent language as a selected session row and selected workspace tab, but at the sidebar's existing row height. This gives the user one selection grammar across all navigation levels.

## Elevation & Depth
Use tonal layering rather than shadows. The hierarchy is `background` < `panel` < `editor` / `raised`; 1px borders clarify pane boundaries. Avoid drop shadows, gradients, glass effects, and glow. The only persistent accent shape is the narrow header mark and selected-state cue.

## Shapes
Use the existing compact tool shape language: mostly square structural surfaces, `6px` controls, `8px` metric cards, and `4px` list rows. Do not make every control pill-shaped. Full pills are allowed only for mutually exclusive source filters if the existing Ely control requires them; their height and typography must remain consistent.

## Components

### Pane header
- Height `44px`; horizontal padding `12px`; bottom border `1px {colors.border}`.
- Accent mark `3px x 16px`, `rounded.sm`.
- Title uses `pane-title`. Count/status uses `meta` and is aligned to the trailing edge where space permits.
- Same implementation contract for the report and session index; only title/count content changes.

### Metric card
- Three per overview at desktop; two for workspace detail.
- `metric-card` padding `16px`, title above value, supporting copy below.
- Value uses `metric`; labels use `body`; support copy uses `meta`.
- Icon is a quiet trailing glyph, not the visual focus. Do not add separate colored backgrounds per metric.
### Search and filters

- Coding-agent filters use `agent-filter-chip`: logo first, then agent name, then tabular count. Logo is `16px`, label gap is `8px`, chip gap is `8px`, and chip height is `36px` to match the supplied reference.
- Use the existing SVG assets and stable source mapping: `grok → agent-grok`, `kiro-ide → agent-kiro`, `kiro-cli → agent-kiro-cli`, `omp → agent-omp`, `pi → agent-pi`, `devin → agent-devin`, `dsh → agent-dsh`. `claude-code`, `codex`, and `cursor` use the shared `scope` glyph until a logo asset is added.
- The `All` chip uses the shared scope/grid icon rather than an agent logo. Its count remains the total across visible sources.
- Selected chips use `agent-filter-chip-selected`, with sufficient contrast between logo, label, and count. Unselected chips use `agent-filter-chip` and muted text.
- Keep one wrapping row below search. Preserve the current source filter values, counts, and single-select behavior; adding logos is presentation-only.
- Every chip is a keyboard-focusable single-select control with an accessible label containing the full agent name and count. Selection must be exposed through `aria-selected` or the existing Ely equivalent.
- Keyboard focus must be visible and must not depend on hover or color alone.

### Agent filter chip
- A source filter chip is a compact, pill-shaped control, not a status badge.
- Layout: `16px` logo, `8px` gap, sentence-case agent name, `8px` gap, tabular count. Keep the logo at a fixed size so labels align across agents.
- Use the source's existing logo asset without recoloring it when the logo carries brand identity. If the active lavender surface reduces contrast, preserve the logo's silhouette and add text contrast rather than applying a glow or a second accent hue.
- `All` is the only non-agent option and uses the scope/grid glyph.
- At narrow widths chips wrap naturally; do not truncate the agent name or hide the logo. If the row cannot fit, allow a second line before reducing type size.
- Tooltip is optional for a fully visible chip, but the accessible label is required in all cases.

### Section heading
- Use one shared helper for Source, Components, Skill, MCP, and report subsections.
- `label`, muted color, accent dash or equivalent leading marker. Vertical spacing: `24px` before a new major section, `8px` after heading.
- Do not use a heading plus a separate decorative border for the same boundary.

### Charts and usage bars
- Keep chart colors derived from the single accent plus semantic tones, with stable mapping across sections.
- Legend labels and values are required. Chart-only communication is not acceptable.
- Usage bars use a quiet `raised` track and accent fill. No filled progress track for comparisons unless it represents actual usage.

### Actions and status
- `Rescan` is the primary accent action.
- `Reveal in Finder` and `Copy analysis` are quiet secondary actions with identical height and icon alignment.
- Loading uses the existing breathing mark and an inline working row. Preserve reduced-motion behavior.
- Errors and unavailable cache data use concise inline awareness text; do not leave blank chart regions.

## Do's and Don'ts
- Do make the workspace overview, Sessions list, and session detail feel like one surface: shared pane-header rhythm, borders, focus treatment, typography roles, and selection grammar.
- Do use `16px` inset for overview/detail content, `12px` inset for Sessions controls/list, and the same inset for action rows as their pane.
- Do let density differ by purpose: the Sessions pane is compact navigation; the session detail pane is analytical.
- Do preserve all current data semantics, source labels, filtering rules, virtualized loading, and action behavior.
- Do use tabular numerals for counts, tokens, bytes, percentages, and durations.
- Do provide visible keyboard focus and retain accessible icon labels/tooltips.
- Don't turn the Sessions pane into a second dashboard.
- Don't add a separate decorative background around the Sessions pane.
- Don't double-border a pane header, control band, or scroll body.
- Don't add a second scroll surface inside either side of the selected-session split.
- Don't use multiple accent hues to differentiate ordinary agents; source logos may retain their existing identity treatment because they identify the coding agent.
- Don't replace agent logos with generic circles, initials, or emoji.
- Don't change route/CLI behavior, data models, cache semantics, or session filtering semantics as part of this redesign.

### Visual consistency
- [x] Workspace detail always exposes `Overview` and `Sessions` as persistent panes, not tabs.
- [x] Selecting a session shows a narrow session list beside a wide session detail, under a Back and breadcrumb bar.
- [x] Sessions has no separate decorative background behind its content.
- [ ] Session detail uses the existing editor surface and shared pane-header rhythm.
- [ ] Selected sidebar item, selected session row, and active pane boundaries use the same selection/contrast grammar.
- [ ] Metric cards, controls, rows, headings, split handles, and chart blocks use only documented radii and spacing.

### Information hierarchy
- [x] `Overview` preserves the workspace aggregate content.
- [x] `Sessions` remains visible beside `Overview` with no selection.
- [x] With a selection, the list remains usable and the detail appears beside it.
- [x] Search and source filters stay pinned above the virtualized session list.
- [ ] Each visible coding-agent filter chip shows the correct 16px logo, agent name, and count; the selected chip matches the supplied lavender treatment.
- [x] Session titles remain the primary row label; source identity remains visible.
- [ ] Each active pane has one scroll surface.

### Behavior and accessibility
- [ ] Existing search, source/workspace filters, hide-noise behavior, session selection, rescan, reveal, copy, loading, empty, and error behavior remain intact.
- [x] Entering a workspace clears session selection and renders the Overview and Sessions panes.
- [ ] Selecting a session replaces the Overview pane with the session detail; the list stays beside it. The list switches to the session's own workspace and scrolls to its highlighted row.
- [ ] Hover, selected, focus, disabled/unavailable, loading, and empty states are visually distinct.
- [ ] All icon-only controls retain a tooltip or accessible name.
- [ ] Agent filter chips remain keyboard-focusable single-select controls with accessible labels.
- [ ] Text and interactive controls meet WCAG AA contrast targets against their actual surfaces.
- [ ] Reduced-motion behavior remains respected.

### Scope guard
- [ ] This redesign changes presentation only; no analyzer, scan, cache, CLI, or session model semantics change.
- [ ] No new UI dependency or font dependency is introduced.
- [x] Implementation is validated in the actual Promptscope Dev window with no selection and with a selected session, including narrow and wide window sizes.
