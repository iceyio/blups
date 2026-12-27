import { cleanup, render, screen } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import App from './App.svelte'
import { FakeSocket, project, refuse, serve, snapshot, stubCanvas } from './lib/testing'

afterEach(() => {
  cleanup()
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
