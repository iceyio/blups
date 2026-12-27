import { expect, test } from 'vitest'
import { MIN_AREA, pack, type Slot } from './pack'

// 1 byte = 1 px here
const slot = (key: string, mem: number, trouble = false): Slot => ({ key, mem, trouble })
const small = (count: number, mem = MIN_AREA / 10) => Array.from({ length: count }, (_, n) => slot(`s${n}`, mem + n))

test('all alone while the small ones add little', () => {
  const slots = [slot('gitea', MIN_AREA * 100), ...small(3)]
  expect(pack(slots, 1, MIN_AREA * 103)).toEqual({ alone: ['gitea', 's0', 's1', 's2'], little: [] })
})

test('the smallest join until it fits', () => {
  // each small one adds ~0.9 of the minimum, 10% of the fill is 3
  const slots = [slot('gitea', MIN_AREA * 30), ...small(8)]
  const { alone, little } = pack(slots, 1, MIN_AREA * 30)
  expect(little).toEqual(['s0', 's1', 's2', 's3', 's4', 's5'])
  expect(alone).toEqual(['gitea', 's6', 's7'])
})

test('trouble is never hidden', () => {
  const slots = [...small(12), slot('discord-bot', 1, true)]
  const { alone, little } = pack(slots, 1, MIN_AREA)
  expect(alone).toEqual(['discord-bot'])
  expect(little.length).toBe(12)
})

test('one small jelly stays alone', () => {
  const slots = [slot('gitea', MIN_AREA * 2), slot('discord-bot', 1)]
  expect(pack(slots, 1, MIN_AREA * 2)).toEqual({ alone: ['gitea', 'discord-bot'], little: [] })
})

test('the smallest jelly can be tapped', () => {
  expect(MIN_AREA).toBeGreaterThanOrEqual(44 * 44)
})
