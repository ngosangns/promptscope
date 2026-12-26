// The numbers the pane shows, over whole ranges of inputs, and the two copies of
// them (view.js, and the one inside client.js that ships) against each other.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import * as view from './view.js'

const source = readFileSync(new URL('./client.js', import.meta.url), 'utf8')
const from = source.indexOf('const NUMBER')
const to = source.indexOf('const CSS')
assert.ok(from > 0 && to > from, 'client.js no longer holds its copy where this test looks')
const shipped = new Function(`${source.slice(from, to)}; return { count, duration, occupancy, sessionView }`)()

const ODD = [undefined, null, NaN, Infinity, -Infinity, -1, 0, 0.4, 1, 999.5, 1000, 59949, 59950, 1e12,
  '', ' ', ' a ', '7', true, {}, [], { turn: 1 }]

function random(seed) {
  return () => (seed = (seed * 48271) % 2147483647) / 2147483647
}

test('both copies answer alike', () => {
  const next = random(1)
  const pick = () => ODD[Math.floor(next() * ODD.length)]
  for (let round = 0; round < 20000; round++) {
    const value = round % 2 ? pick() : next() * 10 ** Math.floor(next() * 9)
    assert.equal(shipped.count(value), view.count(value))
    assert.equal(shipped.duration(value), view.duration(value))
    const pressure = { projectedTokens: pick(), pressureTokens: pick(), contextWindow: pick() }
    assert.deepEqual(shipped.occupancy(pressure), view.occupancy(pressure))
    const input = {
      sessionId: pick(), title: pick(), usage: pick(), pressure, breakdown: pick(), stats: pick(),
      turns: next() < 0.2 ? pick() : [pick(), { turn: pick(), prompt: pick(), response: pick() }],
    }
    assert.deepEqual(shipped.sessionView(input), view.sessionView(input))
  }
})

test('a duration never shows 60 seconds or more beside the minutes', () => {
  for (let ms = 1; ms <= 4 * 3_600_000; ms += ms < 200_000 ? 1 : 977) {
    const shown = view.duration(ms)
    const minutes = /^(\d+) min (\d+) s$/.exec(shown)
    if (minutes) assert.ok(Number(minutes[2]) < 60 && Number(minutes[1]) >= 1, `${ms}: ${shown}`)
    else if (shown.endsWith(' ms')) assert.ok(ms < 1000, `${ms}: ${shown}`)
    else assert.ok(parseFloat(shown) < 60, `${ms}: ${shown}`)
  }
})

test('the context meter stays on the bar and needs a window', () => {
  for (let used = 0; used <= 400; used++) {
    for (let window = -1; window <= 200; window++) {
      const shown = view.occupancy({ projectedTokens: used, contextWindow: window })
      if (window <= 0) assert.equal(shown, null)
      else assert.ok(shown.percent >= 0 && shown.percent <= 100 && (used >= window) <= (shown.percent >= 99))
    }
  }
})
