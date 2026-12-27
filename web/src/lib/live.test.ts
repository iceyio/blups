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
  const bytes = Uint8Array.from([0xa1, 0x62, 0x61, 0x74, 0x1b, 0, 0, 0, 4, 0, 0, 0, 0])
  FakeSocket.all[0].dispatchEvent(new MessageEvent('message', { data: bytes.buffer }))
  expect(live.snapshot).toEqual({ at: 17179869184 })
})

test('reconnect', async () => {
  const routes: Record<string, unknown> = { 'GET /api/history': { gitea: [] } }
  const asked = serve(routes)
  stop = live.start(() => {})
  await later(0)
  FakeSocket.all[0].open()
  FakeSocket.all[0].say(snapshot([project('gitea', 5e8)]))
  expect([live.connected, live.snapshot?.projects[0].key, live.history]).toEqual([true, 'gitea', { gitea: [] }])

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
