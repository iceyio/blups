import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { live } from './live.svelte'
import { FakeSocket, project, refuse, serve, snapshot } from './testing'

let stop = () => {}
const later = (ms: number) => vi.advanceTimersByTimeAsync(ms)
const see = (state: 'visible' | 'hidden') => {
  vi.spyOn(document, 'visibilityState', 'get').mockReturnValue(state)
  document.dispatchEvent(new Event('visibilitychange'))
}

beforeEach(() => void vi.useFakeTimers())
afterEach(() => {
  stop()
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('big numbers are numbers', async () => {
  serve({ 'GET /api/history': {} })
  stop = live.start(() => {})
  await later(0)
  FakeSocket.all[0].open()
  // 2^34 as 8 bytes, like the server
  const text = (words: string) => [0x60 + words.length, ...new TextEncoder().encode(words)]
  const bytes = Uint8Array.from([0xa2, ...text('at'), 0x1b, 0, 0, 0, 4, 0, 0, 0, 0, ...text('projects'), 0x80])
  FakeSocket.all[0].dispatchEvent(new MessageEvent('message', { data: bytes.buffer }))
  expect(live.snapshot).toEqual({ at: 17179869184, projects: [] })
})

test('reconnect', async () => {
  const routes: Record<string, unknown> = { 'GET /api/history': { gitea: [] } }
  const asked = serve(routes)
  stop = live.start(() => {})
  await later(0)
  FakeSocket.all[0].open()
  FakeSocket.all[0].say(snapshot([project('gitea', 5e8)]))
  expect([live.connected, live.snapshot?.projects[0].key, live.history.gitea.length]).toEqual([true, 'gitea', 1])

  delete routes['GET /api/history']
  FakeSocket.all[0].drop()
  expect(live.connected).toBe(false)
  expect(live.snapshot, 'the last known jar stays').not.toBeNull()
  const gaps = []
  for (const wait of [1, 2, 4, 8, 15, 15]) {
    const before = asked.length
    await later(wait * 1000 - 1)
    expect(asked.length, `quiet for ${wait} s`).toBe(before)
    await later(1)
    gaps.push(asked.length - before)
  }
  expect(gaps).toEqual([1, 1, 1, 1, 1, 1])

  routes['GET /api/history'] = { gitea: [], discourse: [] }
  await later(15_000)
  FakeSocket.all[1].open()
  expect([live.connected, Object.keys(live.history)]).toEqual([true, ['gitea', 'discourse']])
  FakeSocket.all[1].drop()
  await later(1000)
  expect(FakeSocket.all.length).toBe(3)
})

test('a page that wakes up tries at once', async () => {
  serve({ 'GET /api/history': {} })
  stop = live.start(() => {})
  await later(0)
  FakeSocket.all[0].open()
  FakeSocket.all[0].drop()
  see('visible')
  await later(0)
  expect(FakeSocket.all.length).toBe(2)
  FakeSocket.all[1].open()

  // the old connection may be dead after sleep
  see('hidden')
  await later(5_000)
  see('visible')
  await later(0)
  expect(FakeSocket.all.length, 'a glance at another tab').toBe(2)
  see('hidden')
  await later(60_000)
  see('visible')
  await later(0)
  expect([FakeSocket.all.length, FakeSocket.all[1].closed, live.connected]).toEqual([3, true, true])
  await later(60_000)
  expect(FakeSocket.all.length, 'only one retry runs').toBe(3)
})

test('history grows with the page open', async () => {
  const minute = { at: 1000, mem: 5, cpu: 1, ms: 9, slow: false }
  serve({ 'GET /api/history': { gitea: [minute] } })
  stop = live.start(() => {})
  await later(0)
  const say = (at: number, mem: number) =>
    FakeSocket.all[0].say(snapshot([project('gitea', mem), project('new', 1), project('off', 0, { presence: 'stopped' })], { at }))
  say(30_000, 6)
  expect(live.history).toEqual({ gitea: [minute], new: [{ at: 30_000, mem: 1, cpu: 1, ms: 90, slow: false }] })
  say(61_000, 7)
  say(62_000, 8)
  expect(live.history.gitea.map(({ at, mem }) => [at, mem])).toEqual([[1000, 5], [61_000, 7]])
  say(61_000 + 3 * 3_600_000, 9)
  expect(live.history.gitea.map(({ mem }) => mem), 'three hours are enough').toEqual([7, 9])
})

test('a project that comes later brings its history', async () => {
  const minute = (at: number) => ({ at, mem: 5, cpu: 1, ms: 9, slow: false })
  const routes: Record<string, unknown> = { 'GET /api/history': { gitea: [minute(1000)] } }
  const asked = serve(routes)
  stop = live.start(() => {})
  await later(0)
  const [gitea, back] = [project('gitea', 6), project('back', 1)]
  FakeSocket.all[0].say(snapshot([gitea], { at: 30_000 }))
  expect(asked.length).toBe(1)
  routes['GET /api/history'] = { gitea: [minute(1000)], back: [minute(500)] }
  FakeSocket.all[0].say(snapshot([gitea, back], { at: 32_000 }))
  FakeSocket.all[0].say(snapshot([gitea, back], { at: 34_000 }))
  await later(0)
  expect(live.history.back).toEqual([minute(500)])
  FakeSocket.all[0].say(snapshot([gitea, back], { at: 36_000 }))
  await later(0)
  expect(asked.length, 'asked once, not at every snapshot').toBe(2)
})

test('a lost session stops the retries', async () => {
  serve({ 'GET /api/history': refuse(401, 'log in first.') })
  const out = vi.fn()
  stop = live.start(out)
  await later(60_000)
  expect([out.mock.calls.length, FakeSocket.all.length]).toEqual([1, 0])
})

test('stopping leaves nothing running', async () => {
  const asked = serve({ 'GET /api/history': {} })
  live.start(() => {})()
  await later(60_000)
  expect([asked.length, FakeSocket.all.length]).toEqual([1, 0])
})
