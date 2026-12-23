import assert from 'node:assert/strict'
import { occupancy, sessionView, count, duration } from './view.js'

const full = sessionView({
  sessionId: 's-1',
  title: '  Port the pane  ',
  pressure: { projectedTokens: 80000, pressureTokens: 1000, contextWindow: 100000 },
  usage: { uncachedInputTokens: 10, outputTokens: 20, cacheReadTokens: 3, cacheWriteTokens: 4 },
  breakdown: { systemTokens: 100, toolsTokens: 50, messageTokens: 25 },
  turns: [{ turn: 1, prompt: ' hello ', response: '' }, { turn: 'bad' }, null],
  stats: { turns: 1, steps: 4, llmMs: 1500, toolMs: 0 },
})

assert.equal(full.sessionId, 's-1')
assert.equal(full.title, 'Port the pane')
assert.deepEqual(full.occupancy, { percent: 80, used: 80000, window: 100000 })
assert.equal(full.turns.length, 1)
assert.equal(full.turns[0].prompt, 'hello')
assert.equal(full.turns[0].response, null)
assert.equal(occupancy({ pressureTokens: 50, contextWindow: 100 }).percent, 50)
assert.equal(occupancy({ projectedTokens: 10 }), null)
assert.equal(occupancy(null), null)

const empty = sessionView({ sessionId: 4 })
assert.equal(empty.sessionId, '')
assert.equal(empty.title, null)
assert.equal(empty.occupancy, null)
assert.deepEqual(empty.turns, [])
assert.equal(count(1500), '1,500')
assert.equal(count('no'), null)
assert.equal(duration(0), null)
assert.equal(duration(1500), '1.5 s')

console.log('session view checks passed')
