# Session pane

## Problem

The user wants the Promptscope session view inside DeepSeek Harness. The pane shows only while a session is open. The pane shows only that session.

The right column already exists. `rightbar` is empty when no session is selected. `rightbar.session` is scoped to one session. A page type registers with `ctx.sidebarRightTabs.register`, then puts its body in `sidebar.right.pane.tab` under its own id. The Files page and the task page use that path. Replacing `rightbar` would hide Files, the terminal, and the document preview.

The open session already has its own data. The tab props include `sessionId` and `useProjection`. Shipped units are `tokenUsage`, `contextPressure`, `contextBreakdown`, `turnOutline`, and `sessionStats`. A projection applies to one session log. It cannot see another session.

Promptscope's window is a different product. It scans every agent, then shells out to `promptscope report <id> <locator>`. That report is not this session's log. Copying it would show a library, and it would show other agents. That fails both constraints.

## Usage (caller's view)

Open a session. Open the right sidebar. Pick Session from the guide. The pane shows that session.

```js
ctx.sidebarRightTabs.register({
  id: '@local/dsh-session-pane/session',
  kind: 'sessionPane',
  priority: 'extension',
  title: () => t('tab.title'),
  guide: [{ id: 'session', order: 40, title: () => t('guide.title'), description: () => t('guide.description'), icon: SessionIcon }],
})
```

The body reads only the injected session.

```js
function SessionPane({ sessionId, useProjection, useSessions, t }) {
  const title = useSessions((s) => s.byId[sessionId]?.title)
  const usage = useProjection('tokenUsage')
  const pressure = useProjection('contextPressure')
  const breakdown = useProjection('contextBreakdown')
  const turns = useProjection('turnOutline')
  const stats = useProjection('sessionStats')
  return view({ title, usage, pressure, breakdown, turns, stats })
}
```

No other session id enters the component.

## Shape

One client module. No host projection. No CLI.

`SessionView` is the only data shape. A pure function builds it from the five projection values and the session title. The React body calls that function and renders the result. Missing projections stay empty sections. They are not errors. A projection key that this Harness does not publish is `undefined`, and the section says the data is not on this session.

`priority: 'extension'` keeps the registration off the builtin band. The kind `sessionPane` is new, so it does not replace Files or the guide.

The pane does not call `openTab` on startup. The guide card is the way in. The column stays collapsed until the user opens it. That matches "show the right pane when in a session": the seat exists only then, and the page is one guide pick away.

## Synthesis decision

Base is the session-tab sketch. The other sketch was a host projection that re-counts the log, plus a client that reads only that key. The host sketch lost because the shipped projections already hold the numbers, and a second fold would drift from the context meter.

Grafted from the host sketch: the pure `sessionView` function, so the pane can be checked without React. Rejected from it: a new projection key, a zod schema, and a host `apply`.

Rejected outright: spawning `promptscope report`. That reads the library.

## Tradeoffs accepted

- The pane shows DSH session data, not a Promptscope report of Grok, Codex, or Claude. The user asked for the open session.
- Context percent uses `projectedTokens`, then `pressureTokens`, divided by `contextWindow`. That is the context meter's formula. Estimated `bytes / 4` is not shown.
- Turn rows are the outline previews, not the full Promptscope trail. The conversation column already shows the trail.
- The first version does not auto-open the tab. One guide card is the control.

## Alternatives considered

- A new `sessionPane` projection. It hides the five keys behind one wire view. It also duplicates `tokenUsage` and `contextBreakdown`, and a plugin cannot extend `SessionProjectionMap`. The five reads stay in one function instead.
- `promptscope report dsh:<id>`. It matches the desktop app. It also shells out, scans the library, and can show a different session if the id lookup is wrong.

## Boot failure and the two rules it taught

The first install failed the Web boot audit: `@local/dsh-session-pane: failed`. Two causes, both fixed:

- The client bundle called `styles.insert(CSS)`. The dynamic module table seeds only `react`, `react-dom`, `@deepseek-ai/cordis`, `zod`, `@tanstack/react-virtual`, `@deepseek-ai/dsh-client-store`, `@deepseek-ai/dsh-client-ui-slots`, `@deepseek-ai/dsh-client-ui-primitives`, and `@deepseek-ai/dsh-client-ui-dockkit`. There is no `styles` seed and no wrapper that adds one. The render now returns a `<style>` element inside the pane, so the CSS disappears with the component.
- The plugin declared `sidebarRightTabs` as a hard injection. A tab registry that arrives late leaves the entry waiting, and the boot audit reports that as a failure. The plugin now injects only `slots` and `locale`, and takes the registry through `ctx.inject(['sidebarRightTabs'], ...)`.

A third rule: the desktop app runs no bundle watcher. An edit to `client.js` does not reach an open page until the row is re-added. `remove_bundle` then `install_bundle` does that, and the page picks the plugin up without a restart.

`simulate.mjs` runs the bundle against stub services and stub React. It catches a missing global, a bad registration, and a render error before an install. `client.test.mjs` asserts what the shipped bundle renders, and `view.test.mjs` covers the pure function.

## Open questions and risks

- The guide icon is a component from this package, not a host primitive. It renders in the harness but has not been seen in the real guide card.

## Next implementation step

Done. The live Client lists `@local/dsh-session-pane/session` as an active occupant of both `sidebar.right.pane.tab` and its title seat.
