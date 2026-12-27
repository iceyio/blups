import { cleanup, render, screen } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { tick } from 'svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { LogLine } from '../lib/api'
import { FakeSocket, serve } from '../lib/testing'
import Logs from './Logs.svelte'

const MARKER = 1_800_000_000_000
const line = (at: number, text: string, more: Partial<LogLine> = {}): LogLine => ({ at, container: 'gitea-web-1', err: false, text, cut: false, ...more })
const many = (count: number, from: number) => Array.from({ length: count }, (_, n) => line(from + n, `line ${from + n}`))
let list: HTMLElement

beforeEach(() => {
  // jsdom has no layout: lines are 20px, 10 are visible
  vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockImplementation(function (this: HTMLElement) {
    return this.children.length * 20
  })
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(200)
  vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get').mockImplementation(function (this: HTMLElement) {
    return [...(this.parentElement?.children ?? [])].indexOf(this) * 20
  })
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

const open = async (props: { marker?: { at: number; text: string } | null; saved?: LogLine[] } = {}) => {
  const all = { of: 'gitea', marker: null, onempty: vi.fn(), ...props }
  const { rerender } = render(Logs, all)
  await vi.waitFor(() => expect(screen.getByRole('log').getAttribute('aria-busy')).toBe('false'))
  await tick()
  list = screen.getByRole('log')
  return { rerender, props: all }
}
const textOf = (row: Element) => row.querySelector('[data-text]')?.textContent ?? row.textContent!.trim()
const texts = () => [...list.children].map(textOf)
const ends = () => [list.children.length, textOf(list.children[0]), textOf(list.lastElementChild!)]
const scrollTo = async (top: number) => {
  list.scrollTop = top
  list.dispatchEvent(new Event('scroll'))
  await tick()
}
const atBottom = () => list.scrollTop + 200 >= list.scrollHeight

test('without a marker: the last lines, at the bottom', async () => {
  const asked = serve({ 'GET /api/projects/gitea/logs': { lines: many(200, 1000), unreadable: [] } })
  await open()
  expect([texts().length, atBottom()]).toEqual([200, true])
  expect(asked.map(({ route }) => route)).toEqual(['GET /api/projects/gitea/logs'])
  expect(String(FakeSocket.all[0].url)).toContain('/api/projects/gitea/logs/live?from=1199')
})

test('with a marker: from two minutes before, at the marker', async () => {
  const lines = [...many(50, MARKER - 60_000), line(MARKER, 'GET /products 200 811ms'), ...many(100, MARKER + 5)]
  serve({ [`GET /api/projects/gitea/logs?from=${MARKER - 120_000}`]: { lines, unreadable: [] } })
  await open({ marker: { at: MARKER, text: '14:02, this is where it got slow' } })
  expect(texts().slice(49, 52)).toEqual([`line ${MARKER - 60_000 + 49}`, '14:02, this is where it got slow', 'GET /products 200 811ms'])
  const mark = 50 * 20
  expect(list.scrollTop).toBeLessThan(mark)
  expect(list.scrollTop + 200).toBeGreaterThan(mark)
})

test('a marker that comes later goes in its place', async () => {
  serve({ 'GET /api/projects/gitea/logs': { lines: [line(1, 'a'), line(5, 'b')], unreadable: [] } })
  const { rerender, props } = await open()
  await rerender({ ...props, marker: { at: 3, text: 'here' } })
  expect(texts()).toEqual(['a', 'here', 'b'])
  await rerender({ ...props, marker: { at: 9, text: 'here' } })
  expect(texts()).toEqual(['a', 'b', 'here'])
  expect(FakeSocket.all.length, 'nothing is loaded again').toBe(1)
})

test('new lines keep the view when the reader has scrolled up', async () => {
  serve({ 'GET /api/projects/gitea/logs': { lines: many(100, 1000), unreadable: [] } })
  await open()
  FakeSocket.all[0].say([line(1099, 'line 1099'), line(1100, 'new')])
  await tick()
  await tick()
  expect([texts().length, texts().at(-1), atBottom()], 'a line that was already there is not repeated').toEqual([101, 'new', true])
  await scrollTo(600)
  FakeSocket.all[0].say([line(1101, 'newer')])
  await tick()
  await tick()
  expect([texts().at(-1), list.scrollTop]).toEqual(['newer', 600])
})

test('the top loads older lines and keeps the place', async () => {
  const asked = serve({
    'GET /api/projects/gitea/logs': { lines: many(200, 1000), unreadable: [] },
    'GET /api/projects/gitea/logs?before=1001': { lines: [...many(50, 950), line(1000, 'line 1000')], unreadable: [] },
    'GET /api/projects/gitea/logs?before=951': { lines: [line(950, 'line 950')], unreadable: [] },
  })
  await open()
  await scrollTo(0)
  await vi.waitFor(() => expect(texts().length).toBe(250))
  await tick()
  expect([texts()[0], list.scrollTop]).toEqual(['line 950', 50 * 20])
  await scrollTo(0)
  await vi.waitFor(() => expect(asked.length).toBe(3))
  await scrollTo(100)
  await scrollTo(0)
  expect([asked.length, texts().length], 'there is nothing older').toEqual([3, 250])
})

// 5000 rows are slow in jsdom
test('at most 5,000 lines are kept', { timeout: 30_000 }, async () => {
  serve({ 'GET /api/projects/gitea/logs': { lines: many(200, 1000), unreadable: [] } })
  await open()
  FakeSocket.all[0].say(many(4900, 1200))
  await vi.waitFor(() => expect(ends()).toEqual([5000, 'line 1100', 'line 6099']))
  // don't scroll away from someone reading older lines
  await scrollTo(1000)
  FakeSocket.all[0].say([line(9000, 'newest')])
  await tick()
  expect([...ends(), FakeSocket.all[0].closed]).toEqual([5000, 'line 1100', 'line 6099', true])
  await userEvent.click(screen.getByRole('button', { name: 'show the newest' }))
  await vi.waitFor(() => expect(ends()).toEqual([200, 'line 1000', 'line 1199']))
  expect(FakeSocket.all.length).toBe(2)
})

test('the container filter', async () => {
  const lines = [line(1, 'one'), line(2, 'two', { container: 'gitea-db-1' }), line(3, 'three')]
  serve({ 'GET /api/projects/gitea/logs': { lines, unreadable: [] } })
  await open({ marker: null })
  await userEvent.selectOptions(screen.getByRole('combobox', { name: 'show' }), 'db')
  expect(texts()).toEqual(['two'])
  FakeSocket.all[0].say([line(4, 'four'), line(5, 'five', { container: 'gitea-db-1' })])
  await vi.waitFor(() => expect(texts()).toEqual(['two', 'five']))
  await userEvent.selectOptions(screen.getByRole('combobox', { name: 'show' }), 'everything')
  expect(texts()).toEqual(['one', 'two', 'three', 'four', 'five'])
})

test('log text is only text', async () => {
  const nasty = '<img src=x onerror="alert(1)">'
  serve({ 'GET /api/projects/gitea/logs': { lines: [line(1, nasty, { err: true, cut: true })], unreadable: [] } })
  await open()
  expect(texts()).toEqual([nasty])
  expect(list.querySelector('img')).toBeNull()
  expect(list.textContent).toContain('(cut)')
  expect(list.children[0].className).toContain('text-bad')
})

test('unreadable logs, failures and nothing at all', async () => {
  const routes: Record<string, unknown> = {
    'GET /api/projects/gitea/logs': { lines: [], unreadable: [{ container: 'gitea-web-1', driver: 'syslog' }] },
  }
  serve(routes)
  const { props } = await open()
  expect(screen.getByText("docker can't read logs from web (driver: syslog).")).toBeTruthy()
  expect(props.onempty).not.toHaveBeenCalled()
  cleanup()
  routes['GET /api/projects/gitea/logs'] = { lines: [], unreadable: [] }
  const second = await open()
  expect(screen.getByText('no log lines yet.')).toBeTruthy()
  expect(second.props.onempty).toHaveBeenCalledTimes(1)
  cleanup()
  delete routes['GET /api/projects/gitea/logs']
  await open()
  expect(screen.getByRole('alert').textContent).toContain("can't reach the server. try again.")
  routes['GET /api/projects/gitea/logs'] = { lines: [line(1, 'back')], unreadable: [] }
  await userEvent.click(screen.getByRole('button', { name: 'try again' }))
  await vi.waitFor(() => expect(texts()).toEqual(['back']))
})

test('saved lines need no server', async () => {
  const asked = serve({})
  await open({ saved: [line(1, 'last words')], marker: { at: 2, text: 'exited with code 1' } })
  expect(texts()).toEqual(['last words', 'exited with code 1'])
  expect([asked.length, FakeSocket.all.length]).toEqual([0, 0])
})

test('a lost stream goes on after the last line, and closing ends it', async () => {
  serve({ 'GET /api/projects/gitea/logs': { lines: [line(7, 'a')], unreadable: [] } })
  await open()
  vi.useFakeTimers()
  FakeSocket.all[0].say([line(9, 'b')])
  FakeSocket.all[0].drop()
  await vi.advanceTimersByTimeAsync(3000)
  vi.useRealTimers()
  expect(String(FakeSocket.all[1].url)).toContain('from=9')
  cleanup()
  expect(FakeSocket.all[1].closed).toBe(true)
})

// vitest fails on leftover errors
test('closing it at any moment of loading is no error', async () => {
  serve({ 'GET /api/projects/gitea/logs': { lines: [line(1, 'a')], unreadable: [] } })
  for (let moment = 0; moment < 40; moment++) {
    render(Logs, { of: 'gitea', marker: null })
    for (let n = 0; n < moment; n++) await Promise.resolve()
    cleanup()
  }
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(document.querySelector('[role=log]')).toBeNull()
})
