import { cleanup, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import { project, snapshot } from '../lib/testing'
import { begun, toasts } from '../lib/toasts.svelte'
import Toasts from './Toasts.svelte'

afterEach(() => {
  cleanup()
  toasts.clear()
  vi.useRealTimers()
})

test('they go away after a while, but not from under the focus', async () => {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
  render(Toasts, { onopen: vi.fn() })
  toasts.add('it broke.')
  toasts.add('it broke.')
  expect((await screen.findAllByRole('alert')).length, 'the same one is there once').toBe(1)
  const button = screen.getByRole('button', { name: 'dismiss' })
  button.focus()
  await vi.advanceTimersByTimeAsync(60_000)
  expect(toasts.all.length).toBe(1)
  button.blur()
  await vi.advanceTimersByTimeAsync(9_000)
  expect(toasts.all.length).toBe(1)
  await vi.advanceTimersByTimeAsync(2_000)
  expect([toasts.all.length, screen.queryByRole('alert')]).toEqual([0, null])
})

test('what is a new alert', () => {
  const crash = (container: string) => ({ kind: 'fellOver' as const, container })
  const before = snapshot([project('gitea', 1, { problems: [crash('gitea-web-1')] }), project('discourse', 1)])
  const now = snapshot([
    project('gitea', 1, { problems: [crash('gitea-web-1'), crash('gitea-db-1'), { kind: 'nearLimit', container: 'gitea-web-1' }] }),
    project('discourse', 1, { problems: [{ kind: 'notAnswering' }] }),
  ])
  expect(begun(before, now).map(({ project, kind, container }) => [project.key, kind, container])).toEqual([
    ['gitea', 'crash', 'gitea-db-1'],
    ['discourse', 'notAnswering', null],
  ])
  expect([begun(now, now), begun(now, before)]).toEqual([[], []])
})
