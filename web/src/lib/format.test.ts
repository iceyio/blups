import { expect, test } from 'vitest'
import { ago, bytes, clock, seconds } from './format'

test('bytes', () => {
  expect([540_000_000, 1_400_000_000, 0].map(bytes)).toEqual(['540 MB', '1.4 GB', '0 MB'])
  expect([999_400_000, 999_600_000, 4_000_000_000].map(bytes)).toEqual(['999 MB', '1 GB', '4 GB'])
})

test('clock is in the time zone of the viewer', () => {
  expect(clock(new Date(2026, 11, 27, 14, 2, 59).getTime())).toBe('14:02')
  expect(clock(new Date(2026, 11, 27, 0, 5).getTime())).toBe('00:05')
  expect(seconds(new Date(2026, 11, 27, 9, 2, 3).getTime())).toBe('09:02:03')
})

test('ago', () => {
  const now = 1_800_000_000_000
  const minute = 60_000
  const at = [0, 59_000, minute, 4 * minute, 60 * minute, 25 * 60 * minute, 72 * 60 * minute, -minute]
  expect(at.map((back) => ago(now - back, now))).toEqual([
    'just now', 'just now', '1 minute ago', '4 minutes ago', '1 hour ago', '1 day ago', '3 days ago', 'just now',
  ])
})
