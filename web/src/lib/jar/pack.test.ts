import { expect, test } from 'vitest'
import { MIN_AREA, pack, type Slot } from './pack'

// 1 byte = 1 px here
const slot = (key: string, mem: number, trouble = false): Slot => ({ key, mem, trouble })
const small = (count: number, mem = MIN_AREA / 10) => Array.from({ length: count }, (_, n) => slot(`s${n}`, mem + n))

test('all alone while the small ones add little', () => {
  const slots = [slot('gitea', MIN_AREA * 100), ...small(3)]
  expect(pack(slots, 1, MIN_AREA * 103)).toEqual([])
})

test('the smallest join until it fits', () => {
  // each small one adds ~0.9 of the minimum, 10% of the fill is 3
  const slots = [slot('gitea', MIN_AREA * 30), ...small(8)]
  expect(pack(slots, 1, MIN_AREA * 30)).toEqual(['s0', 's1', 's2', 's3', 's4', 's5'])
})

test('trouble is never hidden', () => {
  const slots = [...small(12), slot('discord-bot', 1, true)]
  const little = pack(slots, 1, MIN_AREA)
  expect(little).not.toContain('discord-bot')
  expect(little.length).toBe(12)
})

test('one small jelly stays alone', () => {
  const slots = [slot('gitea', MIN_AREA * 2), slot('discord-bot', 1)]
  expect(pack(slots, 1, MIN_AREA * 2)).toEqual([])
})

test('the smallest jelly can be tapped', () => {
  expect(MIN_AREA).toBeGreaterThanOrEqual(44 * 44)
})
