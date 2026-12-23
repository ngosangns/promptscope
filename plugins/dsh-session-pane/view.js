/** One open session, as the right pane draws it. Built only from that session. */

const NUMBER = new Intl.NumberFormat('en')

export function count(value) {
  if (typeof value !== 'number' || !Number.isFinite(value)) return null
  return NUMBER.format(Math.round(value))
}

export function duration(ms) {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return null
  if (ms < 1000) return `${Math.round(ms)} ms`
  const seconds = ms / 1000
  // Round before splitting, so neither form can print 60 seconds.
  if (seconds < 59.95) return `${seconds.toFixed(1)} s`
  const whole = Math.round(seconds)
  return `${Math.floor(whole / 60)} min ${whole % 60} s`
}

/**
 * Context occupancy. Same rule as the conversation context meter:
 * projected tokens win, then pressure tokens, and both need a window.
 */
export function occupancy(pressure) {
  if (pressure == null || typeof pressure !== 'object') return null
  const used = pressure.projectedTokens ?? pressure.pressureTokens
  const window = pressure.contextWindow
  if (typeof used !== 'number' || typeof window !== 'number' || window <= 0) return null
  return {
    percent: Math.min(100, Math.round((used / window) * 100)),
    used,
    window,
  }
}

function text(value) {
  return typeof value === 'string' && value.trim() !== '' ? value.trim() : null
}

function turnRow(entry) {
  if (entry == null || typeof entry !== 'object') return null
  if (typeof entry.turn !== 'number') return null
  return {
    turn: entry.turn,
    prompt: text(entry.prompt),
    response: text(entry.response),
  }
}

/**
 * @param {object} input
 * @param {string} input.sessionId
 * @param {string | null | undefined} input.title
 * @param {object | null | undefined} input.usage
 * @param {object | null | undefined} input.pressure
 * @param {object | null | undefined} input.breakdown
 * @param {unknown} input.turns
 * @param {object | null | undefined} input.stats
 */
export function sessionView(input) {
  const sessionId = typeof input.sessionId === 'string' ? input.sessionId : ''
  const title = text(input.title)
  const usage = input.usage && typeof input.usage === 'object' ? input.usage : null
  const breakdown = input.breakdown && typeof input.breakdown === 'object' ? input.breakdown : null
  const stats = input.stats && typeof input.stats === 'object' ? input.stats : null
  const turns = Array.isArray(input.turns)
    ? input.turns.map(turnRow).filter((row) => row !== null)
    : []
  return {
    sessionId,
    title,
    occupancy: occupancy(input.pressure),
    usage,
    breakdown,
    stats,
    turns,
  }
}
