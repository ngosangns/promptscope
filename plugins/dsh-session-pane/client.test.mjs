// The harness loads client.js, which carries its own copy of view.js because a
// bundle cannot import it. These checks run that shipped copy.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import vm from 'node:vm'
import { duration, sessionView } from './view.js'

const h = (type, props, ...children) =>
  typeof type === 'function'
    ? type({ ...props, children })
    : { type, props: props ?? {}, children }

function load() {
  let bundle
  const window = { __ModuleLoader__: { load: (value) => { bundle = value } } }
  vm.runInNewContext(readFileSync(new URL('./client.js', import.meta.url), 'utf8'), { window })
  const plugin = bundle.factory(() => ({ createElement: h }))
  const slots = new Map()
  const tabs = []
  let dictionaries
  const ctx = {
    effect: (fn) => fn(),
    inject: (_names, callback) => callback(ctx),
    locale: { bind: () => (key) => key, register: (_ns, value) => { dictionaries = value } },
    sidebarRightTabs: { register: (tab) => tabs.push(tab) },
    slots: {
      inject: (_key, callback) => callback(),
      register: (options, component) => slots.set(options.name, component),
    },
  }
  plugin.apply(ctx)
  return { plugin, tabs, dictionaries, Pane: slots.get('sidebar.right.pane.tab') }
}

const { plugin, tabs, dictionaries, Pane } = load()

function render(projections, { sessionId = 's-1', byId = {} } = {}) {
  return Pane({
    sessionId,
    useProjection: (key) => projections[key],
    useSessions: (select) => select({ byId }),
    t: (key) => key,
  })
}

function nodes(node, type, out = []) {
  if (Array.isArray(node)) node.forEach((child) => nodes(child, type, out))
  else if (node && typeof node === 'object') {
    if (node.type === type) out.push(node)
    nodes(node.children, type, out)
  }
  return out
}

const textOf = (node) =>
  Array.isArray(node)
    ? node.map(textOf).join('')
    : node && typeof node === 'object'
      ? textOf(node.children)
      : (node ?? '')

/** `rows.x` label to shown value. */
function rows(tree) {
  const labels = nodes(tree, 'dt').map(textOf)
  const values = nodes(tree, 'dd').map(textOf)
  return Object.fromEntries(labels.map((label, at) => [label, values[at]]))
}

test('registers a new tab kind, needing only slots and locale to boot', () => {
  assert.deepEqual([...plugin.inject], ['slots', 'locale'])
  assert.equal(tabs.length, 1)
  assert.equal(tabs[0].kind, 'sessionPane')
  assert.equal(tabs[0].priority, 'extension')
})

test('every language has every string', () => {
  assert.deepEqual(Object.keys(dictionaries.vi).sort(), Object.keys(dictionaries.en).sort())
})

test('draws only the open session', () => {
  const tree = render({}, {
    sessionId: 's-2',
    byId: { 's-1': { title: 'Other' }, 's-2': { title: '  Mine  ' } },
  })
  assert.equal(textOf(nodes(tree, 'h2')), 'Mine')
  assert.ok(!JSON.stringify(tree).includes('Other'))
})

test('context meter prefers projected tokens and caps at 100', () => {
  const tree = render({
    contextPressure: { projectedTokens: 150, pressureTokens: 10, contextWindow: 100 },
  })
  assert.equal(rows(tree)['rows.used'], '150 (100%)')
  const fallback = render({ contextPressure: { pressureTokens: 25, contextWindow: 100 } })
  assert.equal(rows(fallback)['rows.used'], '25 (25%)')
})

test('a session with no projections shows empty sections, not errors', () => {
  const tree = render({ contextPressure: { projectedTokens: 10 } })
  assert.deepEqual(rows(tree), {})
  assert.equal(textOf(nodes(tree, 'h2')), 'emptyTitle')
  assert.equal(nodes(tree, 'li').length, 0)
  assert.ok(textOf(tree).includes('noTurns'))
})

test('the shipped copy and view.js agree on turns and durations', () => {
  const turns = [{ turn: 1, prompt: ' hello ', response: '' }, { turn: 'bad' }, null]
  const tree = render({ turnOutline: turns })
  assert.equal(nodes(tree, 'li').length, sessionView({ turns }).turns.length)
  assert.equal(textOf(nodes(tree, 'li')), '1turnPrompt: hello')

  for (const [ms, shown] of [
    [900, '900 ms'],
    [59_900, '59.9 s'],
    [59_970, '1 min 0 s'],
    [119_600, '2 min 0 s'],
    [125_000, '2 min 5 s'],
  ]) {
    assert.equal(duration(ms), shown)
    assert.equal(rows(render({ sessionStats: { llmMs: ms } }))['rows.model'], shown)
  }
})
