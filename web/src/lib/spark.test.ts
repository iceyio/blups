import { expect, test } from 'vitest'
import type { Minute } from './api'
import { HEIGHT, HOURS_3, spark, WIDTH } from './spark'

const now = 1_800_000_000_000
const minute = (back: number, mem: number, slow = false): Minute => ({ at: now - back * 60_000, mem, cpu: 0, ms: 1, slow })
const points = (path: string) => path.split(' ').map((point) => point.split(',').map(Number))

test('the last three hours, left to right', () => {
  const { all, slow } = spark([minute(180, 50), minute(178, 100), minute(176, 100)], now)
  expect([all.length, slow.length]).toEqual([1, 0])
  const drawn = points(all[0])
  expect(drawn[0]).toEqual([0, HEIGHT])
  expect(drawn.at(-1)![1]).toBe(HEIGHT)
  // twice the ram, twice the height
  expect(HEIGHT - drawn[2][1]).toBeCloseTo((HEIGHT - drawn[1][1]) * 2, 0)
  expect(Math.max(...drawn.map(([x]) => x))).toBeCloseTo((4 / 180) * WIDTH, 0)
  expect(spark([minute(181, 50)], now).all).toEqual([])
  expect(HOURS_3).toBe(180 * 60_000)
})

test('slow stretches are marked', () => {
  const { slow } = spark([minute(9, 5), minute(8, 5, true), minute(7, 5, true), minute(6, 5), minute(5, 5, true)], now)
  expect(slow.length).toBe(2)
  const [from, to] = [points(slow[0])[0][0], points(slow[0]).at(-1)![0]]
  expect(from).toBeCloseTo(WIDTH * (1 - 8 / 180), 0)
  expect(to).toBeCloseTo(WIDTH * (1 - 6 / 180), 0)
})

test('a time without readings stays empty', () => {
  expect(spark([minute(60, 5), minute(59, 5), minute(20, 5), minute(19, 5)], now).all.length).toBe(2)
})

test('nothing to show', () => {
  expect(spark([], now)).toEqual({ all: [], slow: [] })
  expect(spark([minute(3, 0), minute(2, 0)], now).all[0]).not.toContain('NaN')
})
