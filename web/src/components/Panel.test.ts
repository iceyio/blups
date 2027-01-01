import { cleanup, render, screen, within } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import type { Incident, ProjectNow } from '../lib/api'
import { container, FakeSocket, later, project, refuse, serve } from '../lib/testing'
import { toasts } from '../lib/toasts.svelte'
import Panel from './Panel.svelte'

const NOW = new Date(2026, 11, 27, 14, 31).getTime()
const START = new Date(2026, 11, 27, 14, 2).getTime()
const incident = (more: Partial<Incident> = {}): Incident => ({
  id: 7, project: 'gitea', kind: 'slow', start: START, end: null, count: 1, container: null, exitCode: null, oom: false, read: false, lines: [], ...more,
})
const line = (at: number, text: string) => ({ at, container: 'gitea-web-1', err: false, text, cut: false })
const none = { lines: [], unreadable: [] }

afterEach(() => {
  cleanup()
  toasts.clear()
  vi.unstubAllGlobals()
})

const open = (shown: ProjectNow | null, routes: Record<string, unknown> = {}) => {
  const all: Record<string, unknown> = { 'GET /api/projects/gitea/logs': none, 'GET /api/projects/gitea/incidents': [], ...routes }
  const asked = serve(all)
  const props = { projectKey: 'gitea', name: shown?.name ?? 'gitea', project: shown, now: NOW, memKnown: true, onhide: vi.fn(), onclose: vi.fn() }
  const { rerender, container } = render(Panel, props)
  return { asked, routes: all, props, rerender, container, changes: () => asked.filter(({ route }) => !route.startsWith('GET')) }
}
const button = (name: string | RegExp) => screen.getByRole('button', { name })
// jsdom can't open the menu, e2e covers that
const pick = async (name: string) => userEvent.click(await screen.findByRole('button', { name, hidden: true }))

test('facts and containers', async () => {
  const gitea = project('gitea', 1.4e9, {
    containers: [container('gitea-web-1', { mem: 2e8, cpu: 3.4 }), container('gitea-worker-1', { mem: 1.2e9 }), container('gitea-job-1', { state: 'exited', exitCode: 1, mem: 0 })],
  })
  open(gitea)
  expect(screen.getByRole('heading', { name: 'gitea' })).toBeTruthy()
  expect(screen.getAllByRole('definition').map((one) => one.textContent!.trim())).toEqual(['1.4 GB', '90 ms'])
  const rows = within(screen.getByRole('list', { name: 'containers' })).getAllByRole('listitem').map((row) => row.textContent!.replace(/\s+/g, ' ').trim())
  expect(rows).toEqual(['worker 1.2 GB, cpu 1%', 'web 200 MB, cpu 3%', 'job exited with code 1'])
})

test('logs open at the latest line, even with an alert', async () => {
  const gitea = project('gitea', 5e8, { marker: START, problems: [{ kind: 'slow' }] })
  const { asked } = open(gitea, {
    'GET /api/projects/gitea/incidents': [incident()],
    'GET /api/projects/gitea/logs': { lines: [line(START - 1, 'before'), line(START + 1, 'after')], unreadable: [] },
  })
  await screen.findByText('after')
  expect(screen.getByText('14:02, responses got slow'), 'still marks where it began').toBeTruthy()
  expect(asked.filter(({ route }) => route.includes('around='))).toEqual([])
  expect(button('more, alerts: 1 unread')).toBeTruthy()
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

test('an alert goes to its line in the logs', async () => {
  const then = START - 86_400_000
  const old = incident({ id: 3, start: then, end: then + 12 * 60_000 })
  const { asked } = open(project('gitea', 5e8), {
    'GET /api/projects/gitea/logs': { lines: [line(NOW, 'today')], unreadable: [] },
    'GET /api/projects/gitea/incidents': [old],
    [`GET /api/projects/gitea/logs?around=${then}`]: { lines: [line(then - 1, 'before'), line(then + 1, 'after')], unreadable: [], more: true },
  })
  await screen.findByText('today')
  await pick('alerts 1')
  await userEvent.click(await screen.findByRole('button', { name: 'unread: 26 dec, 14:02, slow responses for 12 minutes' }))
  await screen.findByText('after')
  expect([...screen.getByRole('log').children].map((row) => row.querySelector('[data-text]')?.textContent ?? row.textContent)).toEqual([
    'before', '26 dec, 14:02, responses got slow', 'after',
  ])
  expect([screen.queryByRole('dialog'), asked.some(({ route }) => route === 'GET /api/incidents/3')], 'docker had it all').toEqual([null, false])
  await userEvent.click(button('latest'))
  await screen.findByText('today')
  expect(screen.queryByText('26 dec, 14:02, responses got slow')).toBeNull()
})

test('an alert that was opened is read, and no longer counted', async () => {
  const alerts = [incident({ id: 3 }), incident({ id: 2, kind: 'ramJump', end: NOW }), incident({ id: 1, kind: 'ramJump', read: true })]
  const { changes } = open(project('gitea', 5e8), {
    'GET /api/projects/gitea/incidents': alerts,
    [`GET /api/projects/gitea/logs?around=${START}`]: none,
    'GET /api/incidents/3': alerts[0],
    'POST /api/incidents/3/read': new Response(null, { status: 204 }),
  })
  await screen.findByRole('button', { name: 'more, alerts: 2 unread' })
  await pick('alerts 2')
  await userEvent.click(screen.getByRole('button', { name: 'unread: 14:02, slow responses, ongoing' }))
  await screen.findByRole('button', { name: 'more, alerts: 1 unread' })
  await pick('alerts 1')
  await userEvent.click(screen.getByRole('button', { name: '14:02, slow responses, ongoing' }))
  expect(changes().map(({ route }) => route), 'told once').toEqual(['POST /api/incidents/3/read'])
})

test('a crash whose container is gone goes to the saved lines, between those of the others', async () => {
  const crash = incident({ kind: 'crash', container: 'gitea-web-1', exitCode: 1, end: NOW })
  open(project('gitea', 5e8), {
    'GET /api/projects/gitea/logs': { lines: [line(NOW, 'today')], unreadable: [] },
    'GET /api/projects/gitea/incidents': [crash],
    [`GET /api/projects/gitea/logs?around=${START + 1}`]: { lines: [{ ...line(START - 5, 'other'), container: 'gitea-db-1' }, line(NOW, 'today')], unreadable: [], more: false },
    'GET /api/incidents/7': { ...crash, lines: [line(START, 'last words')] },
  })
  await pick('alerts 1')
  await userEvent.click(await screen.findByRole('button', { name: 'unread: 14:02, web exited with code 1' }))
  await screen.findByText('last words')
  expect([...screen.getByRole('log').children].map((row) => row.querySelector('[data-text]')?.textContent ?? row.textContent)).toEqual([
    'other', 'last words', '14:02, exited with code 1', 'today',
  ])
})

test('old lines of another container do not hide the saved ones around an alert', async () => {
  const slow = incident({ end: NOW })
  open(project('gitea', 5e8), {
    'GET /api/projects/gitea/logs': { lines: [line(NOW, 'today')], unreadable: [] },
    'GET /api/projects/gitea/incidents': [slow],
    [`GET /api/projects/gitea/logs?around=${START}`]: { lines: [{ ...line(START - 3_600_000, 'an hour before'), container: 'gitea-db-1' }], unreadable: [], more: false },
    'GET /api/incidents/7': { ...slow, lines: [line(START - 5, 'GET / 200 900ms')] },
  })
  await pick('alerts 1')
  await userEvent.click(await screen.findByRole('button', { name: 'unread: 14:02, slow responses for 29 minutes' }))
  await screen.findByText('GET / 200 900ms')
  expect(screen.getByText('an hour before')).toBeTruthy()
})

test('alerts and settings open over the logs', async () => {
  open(project('gitea', 5e8), { 'GET /api/projects/gitea/logs': { lines: [line(1, 'today')], unreadable: [] } })
  await screen.findByText('today')
  expect(screen.queryByRole('dialog')).toBeNull()
  await pick('alerts')
  expect(within(screen.getByRole('dialog', { name: 'gitea alerts' })).getByText('no alerts so far.')).toBeTruthy()
  await userEvent.click(button('close'))
  expect(screen.queryByRole('dialog')).toBeNull()
  await pick('settings')
  expect(within(screen.getByRole('dialog', { name: 'gitea settings' })).getByLabelText('name')).toBeTruthy()
  expect(screen.getByText('today')).toBeTruthy()
})

test('alerts that are not loaded yet, or failed to, are not called none', async () => {
  const { promise, resolve } = later()
  const { routes } = open(null, { 'GET /api/projects/gitea/incidents': promise })
  expect([!!screen.getByText('loading alerts'), screen.queryByText('no alerts so far.')]).toEqual([true, null])
  resolve(refuse(500, 'no.'))
  await userEvent.click(await screen.findByRole('button', { name: 'try again' }))
  expect(screen.queryByText('no alerts so far.')).toBeNull()
  routes['GET /api/projects/gitea/incidents'] = []
  await userEvent.click(await screen.findByRole('button', { name: 'try again' }))
  expect(await screen.findByText('no alerts so far.')).toBeTruthy()
})

test('booping a multi-container project merges saved crash lines when other containers have logs', async () => {
  const crash = incident({ kind: 'crash', container: 'gitea-web-1', exitCode: 1 })
  const fallen = project('gitea', 2e8, {
    marker: START,
    problems: [{ kind: 'fellOver', container: 'gitea-web-1' }],
    containers: [container('gitea-db-1', { mem: 2e8 })],
  })
  open(fallen, {
    'GET /api/projects/gitea/logs': {
      lines: [{ ...line(START - 5, 'db before'), container: 'gitea-db-1' }, { ...line(START + 5, 'db after'), container: 'gitea-db-1' }],
      unreadable: [],
    },
    'GET /api/projects/gitea/incidents': [crash],
    'GET /api/incidents/7': { ...crash, lines: [line(START, 'last words')] },
  })
  await screen.findByText('last words')
  expect([...screen.getByRole('log').children].map((row) => row.querySelector('[data-text]')?.textContent ?? row.textContent)).toEqual([
    'db before', 'last words', '14:02, exited with code 1', 'db after',
  ])
})

test('opening at latest does not fetch saved lines for an alert older than the loaded logs', async () => {
  const crash = incident({ kind: 'crash', container: 'gitea-web-1', exitCode: 1 })
  const fallen = project('gitea', 2e8, {
    marker: START,
    problems: [{ kind: 'fellOver', container: 'gitea-web-1' }],
    containers: [container('gitea-db-1', { mem: 2e8 })],
  })
  const { asked } = open(fallen, {
    'GET /api/projects/gitea/logs': {
      lines: [{ ...line(START + 60_000, 'newer db line'), container: 'gitea-db-1' }],
      unreadable: [],
    },
    'GET /api/projects/gitea/incidents': [crash],
    'GET /api/incidents/7': { ...crash, lines: [line(START, 'last words')] },
  })
  await screen.findByText('newer db line')
  expect(asked.some(({ route }) => route === 'GET /api/incidents/7')).toBe(false)
})

test('saving says so until the url is checked', async () => {
  const { promise, resolve } = later()
  open(project('gitea', 5e8), { 'PATCH /api/projects/gitea': promise })
  await pick('settings')
  await userEvent.click(button('save'))
  expect(screen.getByRole('status').textContent).toBe('saving')
  expect((button('save') as HTMLButtonElement).disabled).toBe(true)
  expect((button('reset') as HTMLButtonElement).disabled).toBe(true)
  resolve({ check: null })
  await screen.findByText('saved.')
  expect((button('save') as HTMLButtonElement).disabled).toBe(false)
  expect((button('reset') as HTMLButtonElement).disabled).toBe(false)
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
  const { changes, routes } = open(project('gitea', 5e8), { [route]: { check: null } })
  await pick('settings')
  const name = screen.getByLabelText('name') as HTMLInputElement
  expect(name.value).toBe('gitea')
  await userEvent.clear(name)
  await userEvent.type(name, 'My Gitea{Enter}')
  await screen.findByText('saved.')
  await userEvent.click(button('reset'))
  expect(name.value).toBe('gitea')

  routes[route] = { check: { at: 1, ms: 120, status: 200, guessed: false } }
  const url = screen.getByLabelText('url')
  await userEvent.clear(url)
  await userEvent.type(url, 'http://web:3000')
  await userEvent.click(screen.getByRole('radio', { name: 'colour 3' }))
  await userEvent.click(button('save'))
  await screen.findByText('it answered in 120 ms.')
  // only send what changed, so the rest keeps following the labels
  expect(changes().map(({ body }) => body)).toEqual([
    { name: 'My Gitea' }, { name: null, url: null, color: null, hidden: null }, { url: 'http://web:3000', color: 2 },
  ])

  routes[route] = refuse(400, "that's not a web address. it starts with http:// or https://.")
  await userEvent.type(url, 'x{Enter}')
  expect(within(screen.getByRole('dialog')).getByRole('alert').textContent).toContain("that's not a web address.")
  await userEvent.click(button('close'))
  await pick('settings')
  expect([screen.queryByRole('alert'), (screen.getByLabelText('name') as HTMLInputElement).value]).toEqual([null, 'gitea'])
})

test('hide', async () => {
  const { changes, routes, props } = open(project('gitea', 5e8), { 'PATCH /api/projects/gitea': refuse(500, 'no.') })
  await pick('hide')
  await vi.waitFor(() => expect(toasts.all.map(({ text }) => text)).toEqual(['no.']))
  expect(props.onhide).not.toHaveBeenCalled()
  routes['PATCH /api/projects/gitea'] = { check: null }
  await pick('hide')
  await vi.waitFor(() => expect(props.onhide).toHaveBeenCalledTimes(1))
  expect(changes().at(-1)!.body).toEqual({ hidden: true })
})

test('a new number does not undo what is being typed', async () => {
  const { props, rerender } = open(project('gitea', 5e8))
  await pick('settings')
  await userEvent.type(screen.getByLabelText('name'), ' two')
  await rerender({ ...props, project: project('gitea', 6e8) })
  expect((screen.getByLabelText('name') as HTMLInputElement).value).toBe('gitea two')
})

test('without a url it asks for one, with the guess filled in', async () => {
  const speed = { state: 'noUrl', ms: null, usual: null, url: null, guessed: false, guess: 'https://git.example.com' } as const
  const { changes } = open(project('gitea', 5e8, { speed }), { 'PATCH /api/projects/gitea': { check: null } })
  await userEvent.click(button('add url'))
  const url = screen.getByLabelText('url') as HTMLInputElement
  expect([url.value, document.activeElement]).toEqual(['https://git.example.com', url])
  await userEvent.keyboard('{Enter}')
  await screen.findByText('saved.')
  expect(changes().map(({ body }) => body)).toEqual([{ url: 'https://git.example.com' }])
})

test('a removed project shows only its alerts', async () => {
  const crash = incident({ kind: 'crash', exitCode: 1, end: START })
  const { asked, props } = open(null, { 'GET /api/projects/gitea/incidents': [crash], 'GET /api/incidents/7': { ...crash, lines: [line(1, 'last words')] } })
  expect(screen.getByText('gone. its alerts are kept for 14 days.')).toBeTruthy()
  await userEvent.click(await screen.findByRole('button', { name: 'unread: 14:02, exited with code 1' }))
  await screen.findByText('last words')
  expect(screen.queryByRole('button', { name: 'more' })).toBeNull()
  await userEvent.click(button('back'))
  expect(props.onclose).not.toHaveBeenCalled()
  expect([screen.queryByText('last words'), !!button('14:02, exited with code 1')]).toEqual([null, true])
  expect([asked.some(({ route }) => route.includes('/logs')), FakeSocket.all.length]).toEqual([false, 0])
  await userEvent.click(button('back'))
  expect(props.onclose).toHaveBeenCalledTimes(1)
})
