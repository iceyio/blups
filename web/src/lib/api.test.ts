import { afterEach, expect, test, vi } from 'vitest'
import { api, Failed } from './api'
import { refuse, serve } from './testing'

afterEach(() => vi.unstubAllGlobals())

test('odd names are encoded', async () => {
  const asked = serve({})
  await api.logs('my forum/über', { from: 5 }).catch(() => {})
  await api.change('a?b', { name: null }).catch(() => {})
  expect(asked).toEqual([
    { route: 'GET /api/projects/my%20forum%2F%C3%BCber/logs?from=5', body: undefined },
    { route: 'PATCH /api/projects/a%3Fb', body: { name: null } },
  ])
})

test('an error says what the server said', async () => {
  serve({ 'POST /api/login': refuse(401, "that's not the password."), 'GET /api/elsewhere': new Response('<html>', { status: 502 }) })
  await expect(api.login('x')).rejects.toEqual(new Failed(401, "that's not the password."))
  await expect(api.elsewhere()).rejects.toMatchObject({ status: 502, message: 'something went wrong. try again.' })
  await expect(api.history()).rejects.toMatchObject({ status: 0, message: "can't reach the server. try again." })
})
