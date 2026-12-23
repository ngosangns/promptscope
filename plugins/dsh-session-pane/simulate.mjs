// Offline harness: run the client bundle against stub services and a stub React.
import { readFileSync } from 'node:fs'
import vm from 'node:vm'

const file = process.argv[2] ?? new URL("./client.js", import.meta.url).pathname
const code = readFileSync(file, 'utf8')

const calls = []
const captures = []
let registration
const React = {
  createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }),
  useEffect: () => {},
  useState: (v) => [v, () => {}],
}

const window = {
  __ModuleLoader__: {
    load(reg) {
      registration = reg
    },
  },
}

const ctx = {
  effect(fn, label) {
    calls.push(['effect', label])
    const dispose = fn()
    return typeof dispose === 'function' ? dispose : () => {}
  },
  get(name) {
    return ctx[name]
  },
  inject(names, callback) {
    for (const name of names) if (ctx[name] === undefined) return () => {}
    calls.push(['inject', names.join(',')])
    return callback(ctx)
  },
  locale: {
    bind: (ns) => (key) => `${ns}:${key}`,
    register: (ns, dicts) => {
      calls.push(['locale.register', ns, Object.keys(dicts).join(',')])
      return () => {}
    },
  },
  sidebarRightTabs: {
    register(definition) {
      calls.push(['tabs.register', definition.id, definition.kind, definition.priority])
      return () => {}
    },
  },
  slots: {
    inject(key, callback) {
      calls.push(['slots.inject', key])
      return callback()
    },
    register(options, component) {
      if (typeof component !== 'function') throw new Error(`slot body is not a component for ${options.key}`)
      captures.push({ name: options.name, component })
      calls.push(['slots.register', options.name, options.key])
      return () => {}
    },
  },
}

const sandbox = { window, console, Intl, Math, Object, Array, Number, String, JSON }
vm.createContext(sandbox)
vm.runInContext(code, sandbox, { filename: file })

if (registration === undefined) throw new Error('bundle did not call window.__ModuleLoader__.load')
if (registration.id !== '@local/dsh-session-pane') throw new Error(`unexpected id ${registration.id}`)

const exportsValue = registration.factory((spec) => {
  if (spec === 'react') return React
  throw new Error(`unexpected require(${JSON.stringify(spec)})`)
})

if (typeof exportsValue.apply !== 'function') throw new Error('factory did not return apply')
exportsValue.apply(ctx)

const labels = calls.map((call) => call[0])
for (const expected of ['locale.register', 'tabs.register', 'slots.inject', 'slots.register']) {
  if (!labels.includes(expected)) throw new Error(`apply never ran ${expected}`)
}

// Render the body with the injected hook props and a sample session.
const bodyCall = calls.find((call) => call[0] === 'slots.register' && call[1] === 'sidebar.right.pane.tab')
if (bodyCall === undefined) throw new Error('pane body was not registered')
const body = bodyCall
console.log('registered:', JSON.stringify(calls.filter((c) => c[0] !== 'effect')))

console.log('client bundle simulated without throwing')

// Render with stub hook props: a session with data, and an empty one.
const Pane = captures.find((entry) => entry.name === 'sidebar.right.pane.tab').component
const projections = {
  tokenUsage: { uncachedInputTokens: 1200, outputTokens: 340, cacheReadTokens: 9000, cacheWriteTokens: 0 },
  contextPressure: { projectedTokens: 41000, contextWindow: 100000 },
  contextBreakdown: { systemTokens: 9000, toolsTokens: 4000, messageTokens: 28000 },
  turnOutline: [{ turn: 1, prompt: 'port the pane', response: 'done' }],
  sessionStats: { turns: 1, steps: 3, llmMs: 2400, toolMs: 900 },
}
const props = {
  sessionId: 'session-9',
  useProjection: (key) => projections[key],
  useSessions: (selector) => selector({ byId: { 'session-9': { title: 'Right pane' } } }),
  t: (key) => `t:${key}`,
}
const tree = Pane(props)
const flat = JSON.stringify(tree)
if (!flat.includes('session-9')) throw new Error('view did not render the session id')
if (!flat.includes('Right pane')) throw new Error('view did not render the session title')
if (!flat.includes('41')) throw new Error('view did not render context usage')

const empty = Pane({ ...props, useProjection: () => undefined, useSessions: () => undefined })
if (!JSON.stringify(empty).includes('t:emptyTitle')) throw new Error('empty session did not fall back to its title')

console.log('rendered session-9 with context, tokens, turns')
console.log('rendered an empty session without throwing')
