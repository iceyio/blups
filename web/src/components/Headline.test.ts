import { cleanup, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test } from 'vitest'
import Headline from './Headline.svelte'

afterEach(cleanup)
const host = { memTotal: 4e9, memAvailable: 1.3e9, cpuPct: 34.4, diskPct: 61.2, booted: 0 }
const menu = { now: 86_400_000 * 12, onsettings: () => {}, onlogout: () => {} }

test('the headline is announced once', async () => {
  const { container, rerender } = render(Headline, { text: 'gitea is responding slowly.', host, ...menu })
  const announced = screen.getByText('gitea is responding slowly.')
  expect(announced.getAttribute('aria-live')).toBe('polite')
  let changes = 0
  const observer = new MutationObserver((records) => (changes += records.length))
  observer.observe(announced, { childList: true, characterData: true, subtree: true })
  await rerender({ text: 'gitea is responding slowly.', host: { ...host, cpuPct: 50 } })
  expect(container.textContent).toContain('cpu 50%')
  expect(changes).toBe(0)
  await rerender({ text: "no problems detected.", host })
  expect(changes).toBeGreaterThan(0)
})

test('the numbers of the machine', () => {
  const { container } = render(Headline, { text: '', host, ...menu })
  expect(container.textContent).toContain('ram 2.7 of 4 GB, cpu 34%, disk 61%, up 12 days')
})

test('low disk highlights the disk percentage', () => {
  render(Headline, { text: 'low disk space. 92% used.', host: { ...host, diskPct: 92 }, diskLow: true, ...menu })
  expect(screen.getByText('disk 92%').className).toContain('text-bad')
})
