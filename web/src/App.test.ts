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

test('setup asks for a new password', async () => {
  const routes: Record<string, unknown> = {
    'GET /api/session': { state: 'setup' },
    'POST /api/setup': refuse(400, 'use 10 characters or more.'),
    'GET /api/history': {},
  }
  const asked = serve(routes)
  render(App)
  await screen.findByRole('button', { name: 'set password' })
  await userEvent.type(screen.getByLabelText('password'), 'horse{Enter}')
  expect((await screen.findByRole('alert')).textContent).toBe('use 10 characters or more.')
  expect(asked).toContainEqual({ route: 'POST /api/setup', body: { password: 'horse' } })
  routes['POST /api/setup'] = { state: 'ok' }
  await userEvent.click(screen.getByRole('button', { name: 'set password' }))
  await vi.waitFor(() => expect(FakeSocket.all.length).toBe(1))
  expect(screen.queryByLabelText('password')).toBeNull()
})

test('a password chosen elsewhere turns the setup into a login', async () => {
  const routes: Record<string, unknown> = {
    'GET /api/session': { state: 'setup' },
    'POST /api/setup': refuse(409, 'there is a password already.'),
  }
  serve(routes)
  render(App)
  await screen.findByRole('button', { name: 'set password' })
  routes['GET /api/session'] = { state: 'login' }
  await userEvent.type(screen.getByLabelText('password'), 'correct horse{Enter}')
  await vi.waitFor(() => expect(screen.queryByRole('button', { name: 'set password' })).toBeNull())
  expect(screen.getByRole('alert').textContent).toBe('there is a password already.')
})

test('coming back to an old setup page', async () => {
  const routes: Record<string, unknown> = { 'GET /api/session': { state: 'setup' } }
  serve(routes)
  render(App)
  await screen.findByRole('button', { name: 'set password' })
  routes['GET /api/session'] = { state: 'login' }
  window.dispatchEvent(new Event('focus'))
  await vi.waitFor(() => expect(screen.queryByRole('button', { name: 'set password' })).toBeNull())
  screen.getByLabelText('password')
})

test('signed out', async () => {
  stubCanvas({ reducedMotion: true })
  const routes: Record<string, unknown> = { 'GET /api/session': { state: 'ok' }, 'GET /api/history': {} }
  serve(routes)
  render(App)
  await vi.waitFor(() => expect(FakeSocket.all.length).toBe(1))
  FakeSocket.all[0].open()
  FakeSocket.all[0].say(snapshot([project('gitea', 5e8)]))
  await screen.findByText("no problems detected.")
  routes['GET /api/history'] = refuse(401, 'log in first.')
  routes['GET /api/session'] = { state: 'login' }
  FakeSocket.all[0].drop()
  expect((await screen.findByRole('status')).textContent).toBe('lost touch with the server, trying again')
  await screen.findByLabelText('password', {}, { timeout: 3000 })
  expect(screen.queryByRole('button', { name: 'set password' })).toBeNull()
  expect(screen.queryByText("no problems detected."), 'nothing of the jar is left').toBeNull()
})

test('the password can be typed at once, and typed over when it was wrong', async () => {
  serve({ 'GET /api/session': { state: 'login' }, 'POST /api/login': refuse(401, "that's not the password.") })
  render(App)
  const field = (await screen.findByLabelText('password')) as HTMLInputElement
  expect(document.activeElement).toBe(field)
  await userEvent.keyboard('wrong horse{Enter}')
  await screen.findByRole('alert')
  expect([document.activeElement, field.selectionStart, field.selectionEnd]).toEqual([field, 0, 11])
})

const inside = async (projects: ProjectNow[], more: Partial<Snapshot> = {}, routes: Record<string, unknown> = {}) => {
  const drawn = stubCanvas({ reducedMotion: true })
  const known = Object.fromEntries(
    projects.flatMap(({ key }) => {
      const of = `GET /api/projects/${encodeURIComponent(key)}`
      return [[`${of}/logs`, { lines: [], unreadable: [] }], [`${of}/incidents`, []]]
    }),
  )
  const all: Record<string, unknown> = {
    'GET /api/session': { state: 'ok' },
    'GET /api/history': {},
    'GET /api/elsewhere': [],
    'GET /api/notifications': {
      recoveries: true,
      discord: { enabled: false, webhookUrl: null, hasWebhookUrl: false },
      telegram: { enabled: false, botToken: null, hasBotToken: false, chatId: '' },
      email: { enabled: false, host: '', port: 587, security: 'starttls', username: '', password: null, hasPassword: false, from: '', to: '' },
    },
    ...known,
    ...routes,
  }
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
const back = () => screen.getByRole('button', { name: 'back' })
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

test('log out, and every login starts with all projects', async () => {
  const { asked, routes } = await inside([project('gitea', 5e8), project('discourse', 2e8)], {}, {
    'POST /api/logout': refuse(500, 'something went wrong.'),
    'POST /api/login': { state: 'ok' },
  })
  await userEvent.click(row('gitea'))
  await userEvent.click(screen.getByRole('button', { name: 'sign out', hidden: true }))
  expect((await screen.findByRole('alert')).textContent).toBe('something went wrong.')
  routes['POST /api/logout'] = new Response(null, { status: 204 })
  await userEvent.click(screen.getByRole('button', { name: 'sign out', hidden: true }))
  await userEvent.type(await screen.findByLabelText('password'), 'correct horse{Enter}')
  // gitea's logs had one too
  const lives = () => FakeSocket.all.filter(({ url }) => String(url).endsWith('/api/live'))
  await vi.waitFor(() => expect(lives().length).toBe(2))
  lives()[1].open()
  lives()[1].say(snapshot([project('gitea', 5e8), project('discourse', 2e8)]))
  await vi.waitFor(() => expect(row('discourse')).toBeTruthy())
  expect([panel('gitea'), location.hash]).toEqual([null, ''])
  expect(asked.filter(({ route }) => route === 'POST /api/logout').length).toBe(2)
})

// jsdom can't open popovers
test('settings: theme and password', async () => {
  const { asked, routes } = await inside([project('gitea', 5e8)], {}, { 'POST /api/password': refuse(401, "that's not the password.") })
  await userEvent.click(screen.getByRole('button', { name: 'settings', hidden: true }))
  await userEvent.click(screen.getByRole('radio', { name: 'night' }))
  expect([document.documentElement.dataset.theme, localStorage.getItem('theme')]).toEqual(['night', 'night'])
  await userEvent.type(screen.getByLabelText('current password'), 'wrong horse')
  await userEvent.type(screen.getByLabelText('new password'), 'battery staple{Enter}')
  expect((await screen.findByRole('alert')).textContent).toBe("that's not the password.")
  routes['POST /api/password'] = new Response(null, { status: 204 })
  await userEvent.click(screen.getByRole('button', { name: 'change password' }))
  await screen.findByText('password changed. other devices are signed out.')
  expect(asked.at(-1)?.body).toEqual({ current: 'wrong horse', password: 'battery staple' })
  expect((screen.getByLabelText('new password') as HTMLInputElement).value).toBe('')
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
  expect(panel('old')!.textContent).toContain('gone. its alerts are kept for 14 days.')
  await userEvent.click(back())
  await userEvent.click(await screen.findByText('hidden and gone'))
  routes['GET /api/elsewhere'] = [gone]
  await userEvent.click(screen.getByRole('button', { name: 'show again: secret' }))
  await vi.waitFor(() => expect(screen.queryByText('secret')).toBeNull())
  expect(asked.find(({ route }) => route === 'PATCH /api/projects/secret')!.body).toEqual({ hidden: false })

  await userEvent.click(row('discourse'))
  routes['GET /api/elsewhere'] = [gone, { key: 'discourse', name: 'discourse', hidden: true, gone: false }]
  await userEvent.click(screen.getByRole('button', { name: 'hide', hidden: true }))
  await vi.waitFor(() => expect(location.hash).toBe(''))
  say([])
  await screen.findByRole('button', { name: 'show again: discourse' })
})

test('docker is gone', async () => {
  await inside([project('discourse', 2e8)], { dockerOk: false, headline: "can't reach docker." })
  expect(screen.getByText("can't reach docker. is it running, and may blups use its socket? it keeps trying.")).toBeTruthy()
  expect(document.querySelector('canvas')!.parentElement!.className).toContain('grayscale')
})

test('no memory numbers', async () => {
  const { drawn } = await inside([project('discourse', 0), project('gitea', 0)], { memKnown: false })
  expect(screen.getByText(/memory accounting is off on this machine/)).toBeTruthy()
  expect(screen.getByRole('link', { name: 'how to turn it on' }).getAttribute('rel')).toBe('noreferrer')
  expect(drawn.texts()).toEqual(expect.arrayContaining(['discourse', 'gitea']))
  expect([...drawn.texts(), document.body.textContent].join()).not.toMatch(/(^|\D)0 MB/)
})

test('low disk space notice', async () => {
  await inside([project('gitea', 5e8)], {
    diskLow: true,
    headline: 'low disk space. 92% used.',
    host: { memTotal: 4e9, memAvailable: 2e9, cpuPct: 12, diskPct: 92, booted: null },
  })
  expect(screen.getByText('disk 92%').className).toContain('text-bad')
  expect(screen.getByText('low disk space. 92% used.', { selector: 'p.text-bad' })).toBeTruthy()
})

const SLOW = project('gitea', 5e8, { problems: [{ kind: 'slow' }], face: 'sleepy' })
const slowAlert = { id: 7, project: 'gitea', kind: 'slow', start: 1, end: null, count: 1, container: null, exitCode: null, oom: false, read: false }

test('a new alert is announced once, and opens at its line in the logs', async () => {
  const { asked, routes, say } = await inside([project('gitea', 5e8), project('discourse', 2e8, { problems: [{ kind: 'ramJump' }] })])
  expect(screen.queryByRole('region', { name: 'notifications' }), 'what was there already is no news').toBeNull()
  Object.assign(routes, {
    'GET /api/projects/gitea/incidents': [slowAlert],
    'GET /api/projects/gitea/logs?around=1': { lines: [], unreadable: [], more: false },
    'GET /api/incidents/7': { ...slowAlert, lines: [] },
    'POST /api/incidents/7/read': new Response(null, { status: 204 }),
  })
  say([SLOW])
  const toast = await screen.findByRole('button', { name: 'gitea responses got slow' })
  say([{ ...SLOW, mem: 6e8 }])
  await userEvent.click(toast)
  await vi.waitFor(() => expect(asked.some(({ route }) => route === 'POST /api/incidents/7/read')).toBe(true))
  expect(panel('gitea')).not.toBeNull()
  expect(asked.some(({ route }) => route === 'GET /api/projects/gitea/logs?around=1')).toBe(true)
  expect(screen.queryByRole('region', { name: 'notifications' }), 'and it is gone, not back again').toBeNull()
})

test('a press on nothing closes the project', async () => {
  const { drawn } = await inside([project('gitea', 5e8)])
  const canvas = document.querySelector('canvas')!
  const at = (type: string, on: Element, x = 293, y = 4) =>
    on.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: y, pointerId: 1, bubbles: true, cancelable: true }))
  const press = async (from: Element, to = from, x?: number, y?: number) => {
    at('pointerdown', from, x, y)
    at('pointerup', to, x, y)
    at('click', to, x, y)
    await new Promise((done) => setTimeout(done))
  }
  await userEvent.click(row('gitea'))
  const { x, y } = drawn.find('gitea')
  await press(canvas, canvas, x, y)
  await press(screen.getByRole('heading', { name: 'gitea' }))
  await press(screen.getByRole('heading', { name: 'gitea' }), document.querySelector('main')!)
  expect(panel('gitea'), 'not on its jelly, in its panel, or when text was selected from there').not.toBeNull()
  await press(canvas)
  expect([panel('gitea'), location.hash], 'the empty part of the jar').toEqual([null, ''])
  await userEvent.click(row('gitea'))
  await press(document.querySelector('main')!)
  expect(panel('gitea')).toBeNull()
})

test('repeated focus while unreachable does not stack retry timers', async () => {
  vi.useFakeTimers()
  try {
    const routes: Record<string, unknown> = { 'GET /api/session': { state: 'setup' } }
    const asked = serve(routes)
    render(App)
    await vi.advanceTimersByTimeAsync(0)
    expect(asked.length).toBe(1)
    delete routes['GET /api/session']
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(0)
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(0)
    expect(asked.length).toBe(3)
    await vi.advanceTimersByTimeAsync(3000)
    expect(asked.length).toBe(4)
  } finally {
    vi.useRealTimers()
  }
})
