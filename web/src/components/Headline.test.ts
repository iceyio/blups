import { cleanup, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test } from 'vitest'
import Headline from './Headline.svelte'

afterEach(cleanup)
const host = { memTotal: 4e9, memAvailable: 1.3e9, cpuPct: 34.4, diskPct: 61.2 }
const menu = { onsettings: () => {}, onlogout: () => {} }

test('the headline is announced once', async () => {
  const { container, rerender } = render(Headline, { text: 'gitea is sleepy.', host, ...menu })
  const heading = screen.getByRole('heading', { level: 1, name: 'gitea is sleepy.' })
  const announced = heading.closest('[aria-live="polite"]')!
  expect(announced).not.toBeNull()
  let changes = 0
  const observer = new MutationObserver((records) => (changes += records.length))
  observer.observe(announced, { childList: true, characterData: true, subtree: true })
  await rerender({ text: 'gitea is sleepy.', host: { ...host, cpuPct: 50 } })
  expect(container.textContent).toContain('cpu 50%')
  expect(changes).toBe(0)
  await rerender({ text: "everyone's comfy.", host })
  expect(changes).toBeGreaterThan(0)
})

test('the numbers of the machine', () => {
  const { container } = render(Headline, { text: '', host, ...menu })
  expect(container.textContent).toContain('ram 2.7 of 4 GB, cpu 34%, disk 61%')
})
