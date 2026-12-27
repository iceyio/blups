import { cleanup, render, screen } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import type { ProjectNow } from '../lib/api'
import { project, snapshot } from '../lib/testing'
import ProjectList from './ProjectList.svelte'

afterEach(cleanup)

const draw = (projects: ProjectNow[], more = {}) => {
  const props = { snapshot: snapshot(projects, { at: 600_000 }), history: {}, selected: null as string | null, onchoose: vi.fn(), ...more }
  const { container, rerender, component } = render(ProjectList, props)
  const names = () => screen.getAllByRole('button').map((row) => row.querySelector('b')!.textContent)
  return { container, names, props, component, update: (projects: ProjectNow[]) => rerender({ ...props, snapshot: snapshot(projects) }) }
}

test('sorted by RAM, each a button', async () => {
  const { names, props } = draw([project('discourse', 2e8), project('gitea', 1.4e9), project('jellyfin', 5e8)], { selected: 'gitea' })
  expect(names()).toEqual(['gitea', 'jellyfin', 'discourse'])
  expect(screen.getAllByRole('button').map((row) => row.getAttribute('aria-expanded'))).toEqual(['true', 'false', 'false'])
  await userEvent.click(screen.getByRole('button', { name: /jellyfin/ }))
  expect(props.onchoose.mock.calls).toEqual([['jellyfin']])
})

test('it holds still under a pointer or with focus inside', async () => {
  const small = [project('discourse', 2e8), project('gitea', 5e8)]
  const grown = [project('discourse', 9e8), project('gitea', 5e8)]
  const { names, update } = draw(small)
  await userEvent.hover(screen.getByRole('button', { name: /discourse/ }))
  await update(grown)
  expect(names()).toEqual(['gitea', 'discourse'])
  await update([...grown, project('new', 2e9)])
  expect(names(), 'a new one joins at the end').toEqual(['gitea', 'discourse', 'new'])
  await userEvent.unhover(screen.getByRole('button', { name: /discourse/ }))
  expect(names()).toEqual(['new', 'discourse', 'gitea'])

  await update(small)
  await userEvent.tab()
  await update(grown)
  expect(names()).toEqual(['gitea', 'discourse'])
  ;(document.activeElement as HTMLElement).blur()
  await vi.waitFor(() => expect(names()).toEqual(['discourse', 'gitea']))
})

test('a focused row that leaves does not freeze the list', async () => {
  const { names, update } = draw([project('new', 2e9), project('discourse', 2e8), project('gitea', 5e8)])
  await userEvent.tab()
  await update([project('discourse', 2e8), project('gitea', 5e8)])
  await update([project('discourse', 9e8), project('gitea', 5e8)])
  await vi.waitFor(() => expect(names()).toEqual(['discourse', 'gitea']))
})

test('numbers and shapes', () => {
  const slow = { state: 'slow', ms: 810, usual: 90, url: 'http://a/', guessed: false, guess: null } as const
  const minutes = [1, 2, 3].map((n) => ({ at: n * 60_000, mem: 5, cpu: 0, ms: 1, slow: n === 3 }))
  const { container } = draw(
    [
      project('gitea', 1.4e9, { speed: slow, face: 'sleepy', problems: [{ kind: 'slow' }] }),
      project('discourse', 2e8, { speed: { ...slow, state: 'down', ms: null } }),
      project('discord-bot', 1e8, { speed: { ...slow, state: 'noUrl', ms: null } }),
    ],
    { history: { gitea: minutes } },
  )
  const [gitea, discourse, bot] = screen.getAllByRole('button')
  expect([gitea, discourse, bot].map((row) => row.querySelector('[data-speed]')!.textContent!.trim())).toEqual(['810 ms', 'down', '—'])
  expect(gitea.querySelector('[data-speed]')!.className).toContain('text-bad')
  expect(gitea.querySelectorAll('polygon.fill-bad').length).toBe(1)
  expect(discourse.querySelectorAll('polygon').length).toBe(0)
  expect(gitea.textContent).toContain('sleepy')
  expect(container.querySelectorAll('svg[aria-hidden="true"]').length).toBe(3)
})

test('little ones are shown in the list', () => {
  const { component } = draw([project('gitea', 5e8), project('b', 2e6), project('a', 1e6)])
  component.show(['a', 'b'])
  expect(document.activeElement!.textContent).toContain('b')
})
