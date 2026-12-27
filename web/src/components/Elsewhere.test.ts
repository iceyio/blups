import { cleanup, render, screen } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import Elsewhere from './Elsewhere.svelte'

afterEach(cleanup)
const old = { key: 'old', name: 'old', hidden: false, gone: true }
const secret = { key: 'my forum/ü', name: 'secret', hidden: true, gone: false }

test('nothing there, no link', () => {
  const { container } = render(Elsewhere, { all: [], onopen: vi.fn(), onunhide: vi.fn() })
  expect(container.textContent!.trim()).toBe('')
})

test('both kinds', async () => {
  const [onopen, onunhide] = [vi.fn(), vi.fn()]
  render(Elsewhere, { all: [old, secret, { ...old, key: 'both', name: 'both', hidden: true }], onopen, onunhide })
  await userEvent.click(screen.getByText('hidden and gone'))
  await userEvent.click(screen.getByRole('button', { name: 'open old' }))
  await userEvent.click(screen.getByRole('button', { name: 'show again: secret' }))
  expect([onopen.mock.calls, onunhide.mock.calls]).toEqual([[['old']], [['my forum/ü']]])
  expect(screen.getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual(['open old', 'show again: secret', 'open both', 'show again: both'])
})
