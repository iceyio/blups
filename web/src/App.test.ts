import { cleanup, render, screen } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import App from './App.svelte'
import type { ProjectNow, Snapshot } from './lib/api'
import { FakeSocket, project, refuse, serve, snapshot, stubCanvas } from './lib/testing'

afterEach(() => {
  cleanup()
  history.replaceState(null, '', '/')
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('setup asks for the code and a password', async () => {
  const routes: Record<string, unknown> = {
    'GET /api/session': { state: 'setup' },
    'POST /api/setup': refuse(403, "that's not the code. it's in blups's own log."),
    'GET /api/history': {},
  }
  const asked = serve(routes)
  render(App)
  await userEvent.type(await screen.findByLabelText('code'), 'ABCD2345')
  await userEvent.type(screen.getByLabelText('password'), 'correct horse{Enter}')
  expect((await screen.findByRole('alert')).textContent).toBe("that's not the code. it's in blups's own log.")
  expect(asked.at(-1)).toEqual({ route: 'POST /api/setup', body: { code: 'ABCD2345', password: 'correct horse' } })
  routes['POST /api/setup'] = { state: 'ok' }
  await userEvent.click(screen.getByRole('button', { name: 'open the jar' }))
  await vi.waitFor(() => expect(FakeSocket.all.length).toBe(1))
  expect(screen.queryByLabelText('password')).toBeNull()
})

test('signed out', async () => {
  stubCanvas({ reducedMotion: true })
  const routes: Record<string, unknown> = { 'GET /api/session': { state: 'ok' }, 'GET /api/history': {} }
  serve(routes)
  render(App)
  await vi.waitFor(() => expect(FakeSocket.all.length).toBe(1))
  FakeSocket.all[0].open()
  FakeSocket.all[0].say(snapshot([project('gitea', 5e8)]))
  await screen.findByText("everyone's comfy.")
  routes['GET /api/history'] = refuse(401, 'log in first.')
  routes['GET /api/session'] = { state: 'login' }
  FakeSocket.all[0].drop()
  expect((await screen.findByRole('status')).textContent).toBe('lost touch with the server, trying again')
  await screen.findByLabelText('password', {}, { timeout: 3000 })
  expect(screen.queryByLabelText('code')).toBeNull()
  expect(screen.queryByText("everyone's comfy."), 'nothing of the jar is left').toBeNull()
})

const inside = async (projects: ProjectNow[], more: Partial<Snapshot> = {}, routes: Record<string, unknown> = {}) => {
  const drawn = stubCanvas({ reducedMotion: true })
  const known = Object.fromEntries(
    projects.flatMap(({ key }) => {
      const of = `GET /api/projects/${encodeURIComponent(key)}`
      return [[`${of}/logs`, { lines: [], unreadable: [] }], [`${of}/incidents`, []]]
    }),
  )
  const all: Record<string, unknown> = { 'GET /api/session': { state: 'ok' }, 'GET /api/history': {}, 'GET /api/elsewhere': [], ...known, ...routes }
  const asked = serve(all)
  render(App)
  await vi.waitFor(() => expect(FakeSocket.all.length).toBe(1))
  FakeSocket.all[0].open()
  const say = (projects: ProjectNow[], more: Partial<Snapshot> = {}) => FakeSocket.all[0].say(snapshot(projects, more))
  say(projects, more)
  await screen.findByRole('heading', { level: 1 })
  return { drawn, asked, routes: all, say }
}
const ODD = 'my forum/über 🫙 100%'
const boop = (x: number, y: number) => {
  for (const type of ['pointerdown', 'pointerup']) {
    document.querySelector('canvas')!.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: y, pointerId: 1, bubbles: true }))
  }
}
const row = (name: string) => screen.getByRole('button', { name: new RegExp(`^${name}`) })
const back = () => screen.getByRole('button', { name: 'all projects' })
const panel = (name: string) => screen.queryByRole('region', { name })

test('the chosen project is in the address', async () => {
  await inside([project(ODD, 5e8), project('discourse', 2e8)])
  await userEvent.click(row('my forum'))
  expect(panel(ODD)).not.toBeNull()
  expect(location.hash).toBe(`#${encodeURIComponent(ODD)}`)
  await userEvent.click(back())
  expect([panel(ODD), location.hash]).toEqual([null, ''])
  await userEvent.click(row('discourse'))
  history.go(-2)
  await vi.waitFor(() => expect(panel(ODD)).not.toBeNull())
})

test('an open project takes the place of the list, and the focus goes along', async () => {
  await inside([project('gitea', 5e8), project('discourse', 2e8)])
  await userEvent.click(row('discourse'))
  expect(screen.queryByRole('button', { name: /^gitea/ })).toBeNull()
  expect(document.activeElement).toBe(screen.getByRole('heading', { name: 'discourse' }))
  await userEvent.click(back())
  expect(document.activeElement).toBe(row('discourse'))
})

test('a reload opens the same project', async () => {
  history.replaceState(null, '', `/#${encodeURIComponent(ODD)}`)
  await inside([project(ODD, 5e8)])
  expect(panel(ODD)).not.toBeNull()
})

test.each(['#%E0%A4%A', '#not-there', '#'])('a broken address opens nothing: %s', async (hash) => {
  history.replaceState(null, '', `/${hash}`)
  await inside([project('discourse', 2e8)])
  expect(document.querySelector('section')).toBeNull()
})

test('a boop opens the panel, and on a phone brings it into view', async () => {
  const { drawn } = await inside([project('discourse', 5e8)])
  const scroll = vi.fn()
  HTMLElement.prototype.scrollIntoView = scroll
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: query.includes('max-width') }))
  const { x, y } = drawn.find('discourse')
  boop(x, y)
  await vi.waitFor(() => expect(panel('discourse')).not.toBeNull())
  await vi.waitFor(() => expect(scroll).toHaveBeenCalledTimes(1))
})

test('the little ones lead to the list', async () => {
  const { drawn } = await inside([project('gitea', 2e8), ...Array.from({ length: 12 }, (_, n) => project(`tiny-${n}`, 1e6 + n))])
  const { x, y } = drawn.find('12 little ones')
  boop(x, y)
  expect(document.activeElement!.querySelector('b')?.textContent).toBe('tiny-11')
  expect(document.activeElement!.tagName).toBe('BUTTON')
  await userEvent.click(row('gitea'))
  boop(x, y)
  await vi.waitFor(() => expect(document.activeElement!.querySelector('b')?.textContent).toBe('tiny-11'))
  expect(panel('gitea')).toBeNull()
})

test('hidden and gone', async () => {
  const gone = { key: 'old', name: 'old', hidden: false, gone: true }
  const { routes, asked, say } = await inside([project('discourse', 2e8)], {}, {
    'GET /api/elsewhere': [gone, { key: 'secret', name: 'secret', hidden: true, gone: false }],
    'GET /api/projects/old/incidents': [],
    'PATCH /api/projects/secret': { check: null },
    'PATCH /api/projects/discourse': { check: null },
  })
  await userEvent.click(await screen.findByText('hidden and gone'))
  await userEvent.click(screen.getByRole('button', { name: 'open old' }))
  expect(panel('old')!.textContent).toContain('gone. its trouble is kept for 14 days.')
  await userEvent.click(back())
  await userEvent.click(await screen.findByText('hidden and gone'))
  routes['GET /api/elsewhere'] = [gone]
  await userEvent.click(screen.getByRole('button', { name: 'show again: secret' }))
  await vi.waitFor(() => expect(screen.queryByText('secret')).toBeNull())
  expect(asked.find(({ route }) => route === 'PATCH /api/projects/secret')!.body).toEqual({ hidden: false })

  await userEvent.click(row('discourse'))
  await userEvent.click(screen.getByRole('tab', { name: 'settings' }))
  routes['GET /api/elsewhere'] = [gone, { key: 'discourse', name: 'discourse', hidden: true, gone: false }]
  await userEvent.click(screen.getByRole('button', { name: 'hide it' }))
  await vi.waitFor(() => expect(location.hash).toBe(''))
  say([])
  await screen.findByRole('button', { name: 'show again: discourse' })
})

test('docker is gone', async () => {
  await inside([project('discourse', 2e8)], { dockerOk: false, headline: "can't reach docker." })
  expect(screen.getByText('is docker running, and may blups use its socket? it keeps trying.')).toBeTruthy()
  expect(document.querySelector('canvas')!.parentElement!.className).toContain('grayscale')
})

test('no memory numbers', async () => {
  const { drawn } = await inside([project('discourse', 0), project('gitea', 0)], { memKnown: false })
  expect(screen.getByText(/memory accounting is off on this machine/)).toBeTruthy()
  expect(screen.getByRole('link', { name: 'how to turn it on' }).getAttribute('rel')).toBe('noreferrer')
  expect(drawn.texts()).toEqual(expect.arrayContaining(['discourse', 'gitea']))
  expect([...drawn.texts(), document.body.textContent].join()).not.toMatch(/(^|\D)0 MB/)
})
