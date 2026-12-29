import { expect, test } from 'vitest'
import type { Face } from '../api'
import { BEAT, mood, stretch, WOBBLE } from './life'

const minute = Array.from({ length: Math.round(60_000 / BEAT) }, (_, beat) => beat)
const over = (face: Face, key: string) => minute.map((beat) => mood(face, key, beat))

test('jellies blink often, briefly, and not all at once', () => {
  const [gitea, discourse] = ['gitea', 'discourse'].map((key) => over('happy', key).map(({ open }) => open))
  for (const open of [gitea, discourse]) {
    const shut = open.filter((one) => !one).length
    expect(shut).toBeGreaterThanOrEqual(16)
    expect(shut).toBeLessThan(45)
    expect(open.some((one, n) => !one && !open[n + 1] && n + 1 < open.length), 'never shut for two beats').toBe(false)
  }
  expect(gitea).not.toEqual(discourse)
  expect(new Set(over('happy', 'gitea').map(({ look }) => look))).toEqual(new Set([-1, 0, 1]))
})

test('a sleepy one mostly sleeps, and the others keep their eyes', () => {
  const open = over('sleepy', 'gitea').filter((one) => one.open).length
  expect(open).toBeGreaterThan(0)
  expect(open).toBeLessThan(minute.length / 3)
  for (const face of ['stuffed', 'fellOver'] as const) expect(new Set(over(face, 'gitea').map((one) => JSON.stringify(one))).size).toBe(1)
})

test('without a beat, nothing is caught in a blink', () => {
  expect([mood('happy', 'gitea', null), mood('sleepy', 'gitea', null)]).toEqual([{ open: true, look: 0 }, { open: false, look: 0 }])
})

test('a wobble is small and ends as it began', () => {
  expect([stretch(0, 300), stretch(WOBBLE, 300)]).toEqual([1, 1])
  for (let frame = 0; frame <= WOBBLE; frame++) expect(Math.abs(stretch(frame, 300) - 1) * 300).toBeLessThanOrEqual(9)
})
