import { cleanup, render, screen, within } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import type { Incident, ProjectNow } from '../lib/api'
import { container, FakeSocket, project, refuse, serve } from '../lib/testing'
import Panel from './Panel.svelte'

const NOW = new Date(2026, 11, 27, 14, 31).getTime()
const START = new Date(2026, 11, 27, 14, 2).getTime()
const incident = (more: Partial<Incident> = {}): Incident => ({
  id: 7, project: 'gitea', kind: 'slow', start: START, end: null, count: 1, container: null, exitCode: null, oom: false, before: [], lines: [], ...more,
})
const line = (at: number, text: string) => ({ at, container: 'gitea-web-1', err: false, text, cut: false })
const none = { lines: [], unreadable: [] }

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const open = (shown: ProjectNow | null, routes: Record<string, unknown> = {}) => {
  const all: Record<string, unknown> = { 'GET /api/projects/gitea/logs': none, 'GET /api/projects/gitea/incidents': [], ...routes }
  const asked = serve(all)
  const props = { of: 'gitea', name: shown?.name ?? 'gitea', project: shown, now: NOW, memKnown: true, onhide: vi.fn() }
  const { rerender, container } = render(Panel, props)
  return { asked, routes: all, props, rerender, container, changes: () => asked.filter(({ route }) => !route.startsWith('GET')) }
}
const tab = (name: string | RegExp) => screen.getByRole('tab', { name })
const button = (name: string | RegExp) => screen.getByRole('button', { name })

test('facts and containers', async () => {
  const gitea = project('gitea', 1.4e9, {
    containers: [container('gitea-web-1', { mem: 2e8, cpu: 3.4 }), container('gitea-worker-1', { mem: 1.2e9 }), container('gitea-job-1', { state: 'exited', exitCode: 1, mem: 0 })],
  })
  open(gitea)
  expect(screen.getByRole('heading', { name: 'gitea' })).toBeTruthy()
  expect(screen.getByText('1.4 GB. 90 ms, usually 88.')).toBeTruthy()
  const rows = within(screen.getByRole('list', { name: 'containers' })).getAllByRole('listitem').map((row) => row.textContent!.replace(/\s+/g, ' ').trim())
  expect(rows).toEqual(['worker 1.2 GB, cpu 1%', 'web 200 MB, cpu 3%', 'job exited with code 1'])
})

test('logs open at the trouble', async () => {
  const gitea = project('gitea', 5e8, { marker: START, problems: [{ kind: 'slow' }] })
  open(gitea, {
    'GET /api/projects/gitea/incidents': [incident()],
    [`GET /api/projects/gitea/logs?around=${START}`]: { lines: [line(START - 1, 'before'), line(START + 1, 'after')], unreadable: [] },
  })
  await screen.findByText('14:02, this is where it got slow')
  await screen.findByText('after')
})

test('a crashed container that is gone shows its saved lines', async () => {
  const bot = project('gitea', 0, { presence: 'fallen', face: 'fellOver', marker: START, problems: [{ kind: 'fellOver', container: 'gitea-web-1' }], containers: [] })
  const crash = incident({ kind: 'crash', container: 'gitea-web-1', exitCode: 1 })
  open(bot, {
    [`GET /api/projects/gitea/logs?around=${START}`]: none,
    'GET /api/projects/gitea/incidents': [crash],
    'GET /api/incidents/7': { ...crash, lines: [line(START, 'last words')] },
  })
  await screen.findByText('last words')
  // same ms as the crash, so before it
  expect(screen.getByRole('log').lastElementChild!.textContent).toBe('14:02, exited with code 1')
})

test('earlier trouble opens what was saved, and goes back', async () => {
  const old = incident({ id: 3, start: START - 86_400_000, end: START - 86_400_000 + 12 * 60_000 })
  const before = [{ at: 1, mem: 5.4e8, cpu: 1, ms: 90, slow: false }, { at: 2, mem: 1.4e9, cpu: 1, ms: 810, slow: true }]
  open(project('gitea', 5e8), {
    'GET /api/projects/gitea/logs': { lines: [line(1, 'today')], unreadable: [] },
    'GET /api/projects/gitea/incidents': [old],
    'GET /api/incidents/3': { ...old, before, lines: [line(START - 86_400_000, 'back then')] },
  })
  await screen.findByText('today')
  await userEvent.click(await screen.findByRole('tab', { name: 'trouble 1' }))
  expect(screen.queryByText('today')).toBeNull()
  await userEvent.click(await screen.findByRole('button', { name: '26 dec, 14:02, got slow for 12 minutes' }))
  await screen.findByText('back then')
  expect(screen.queryByText('today')).toBeNull()
  expect(screen.getByText('in the 10 minutes before, its ram went from 540 MB to 1.4 GB.')).toBeTruthy()
  await userEvent.click(button('back to the logs of now'))
  await screen.findByText('today')
})

test('logs, trouble and settings each have their own view', async () => {
  open(project('gitea', 5e8), { 'GET /api/projects/gitea/logs': { lines: [line(1, 'today')], unreadable: [] } })
  await screen.findByText('today')
  expect(screen.queryByLabelText('name')).toBeNull()
  tab('logs').focus()
  await userEvent.keyboard('{ArrowRight}')
  expect([document.activeElement, screen.getByText('no trouble so far.') !== null]).toEqual([tab('trouble'), true])
  await userEvent.keyboard('{ArrowRight}')
  expect(screen.getByLabelText('name')).toBeTruthy()
  await userEvent.keyboard('{ArrowRight}')
  await screen.findByText('today')
  expect(screen.getAllByRole('tab').map((one) => [one.getAttribute('aria-selected'), one.tabIndex])).toEqual([['true', 0], ['false', -1], ['false', -1]])
})

test('got it', async () => {
  const fallen = project('gitea', 5e8, { problems: [{ kind: 'fellOver', container: 'gitea-web-1' }] })
  const { changes, props, rerender } = open(fallen, { 'POST /api/projects/gitea/dismiss': new Response(null, { status: 200 }) })
  await userEvent.click(button('got it'))
  expect(changes().map(({ route }) => route)).toEqual(['POST /api/projects/gitea/dismiss'])
  await rerender({ ...props, project: project('gitea', 5e8, { problems: [{ kind: 'notAnswering' }] }) })
  expect(screen.queryByRole('button', { name: 'got it' })).toBeNull()
})

test('settings', async () => {
  const route = 'PATCH /api/projects/gitea'
  const { changes, routes, props } = open(project('gitea', 5e8), { [route]: { check: null } })
  await userEvent.click(tab('settings'))
  const name = screen.getByLabelText('name')
  expect((name as HTMLInputElement).value).toBe('gitea')
  await userEvent.clear(name)
  await userEvent.type(name, 'My Gitea{Enter}')
  await userEvent.click(button('reset name'))

  routes[route] = { check: { at: 1, ms: 120, status: 200, guessed: false } }
  const url = screen.getByLabelText('url')
  await userEvent.clear(url)
  await userEvent.type(url, 'http://web:3000{Enter}')
  await screen.findByText('it answered in 120 ms.')
  await userEvent.click(button('reset url'))

  await userEvent.click(screen.getByRole('radio', { name: 'colour 3' }))
  await userEvent.click(button('reset colour'))
  await userEvent.click(button('reset hiding'))
  expect(props.onhide).not.toHaveBeenCalled()
  await userEvent.click(button('hide it'))
  expect(changes().map(({ body }) => body)).toEqual([
    { name: 'My Gitea' }, { name: null }, { url: 'http://web:3000' }, { url: null }, { color: 2 }, { color: null }, { hidden: null }, { hidden: true },
  ])
  expect(props.onhide).toHaveBeenCalledTimes(1)

  routes[route] = refuse(400, "that's not a web address. it starts with http:// or https://.")
  await userEvent.type(url, 'x{Enter}')
  expect((await screen.findByRole('alert')).textContent).toContain("that's not a web address.")
})

test('a new number does not undo what is being typed', async () => {
  const { props, rerender } = open(project('gitea', 5e8))
  await userEvent.click(tab('settings'))
  await userEvent.type(screen.getByLabelText('name'), ' two')
  await rerender({ ...props, project: project('gitea', 6e8) })
  expect((screen.getByLabelText('name') as HTMLInputElement).value).toBe('gitea two')
})

test('without a url it asks for one, with the guess filled in', async () => {
  const speed = { state: 'noUrl', ms: null, usual: null, url: null, guessed: false, guess: 'https://git.example.com' } as const
  open(project('gitea', 5e8, { speed }))
  await userEvent.click(button('add a url to time it'))
  const url = screen.getByLabelText('url') as HTMLInputElement
  expect([url.value, document.activeElement]).toEqual(['https://git.example.com', url])
})

test('a removed project shows only its trouble', async () => {
  const crash = incident({ kind: 'crash', exitCode: 1, end: START })
  const { asked } = open(null, { 'GET /api/projects/gitea/incidents': [crash], 'GET /api/incidents/7': { ...crash, lines: [line(1, 'last words')] } })
  expect(screen.getByText('gone. its trouble is kept for 14 days.')).toBeTruthy()
  await userEvent.click(await screen.findByRole('button', { name: '14:02, exited with code 1' }))
  await screen.findByText('last words')
  expect(screen.queryByRole('tab')).toBeNull()
  await userEvent.click(button('back to its trouble'))
  expect([screen.queryByText('last words'), !!button('14:02, exited with code 1')]).toEqual([null, true])
  expect([asked.some(({ route }) => route.includes('/logs')), FakeSocket.all.length]).toEqual([false, 0])
})
