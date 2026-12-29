import { expect, test } from 'vitest'
import { bytes, clock, seconds, since } from './format'

test('bytes', () => {
  expect([540_000_000, 1_400_000_000, 0].map(bytes)).toEqual(['540 MB', '1.4 GB', '0 MB'])
  expect([999_400_000, 999_600_000, 4_000_000_000].map(bytes)).toEqual(['999 MB', '1 GB', '4 GB'])
})

test('clock is in the time zone of the viewer', () => {
  expect(clock(new Date(2026, 11, 27, 14, 2, 59).getTime())).toBe('14:02')
  expect(clock(new Date(2026, 11, 27, 0, 5).getTime())).toBe('00:05')
  expect(seconds(new Date(2026, 11, 27, 9, 2, 3).getTime())).toBe('09:02:03')
})

test('since', () => {
  const now = 1_800_000_000_000
  const minute = 60_000
  const at = [-minute, 59_000, 59 * minute, 60 * minute, 48 * 60 * minute - 1, 48 * 60 * minute]
  expect(at.map((back) => since(now - back, now))).toEqual(['0 min', '0 min', '59 min', '1 h', '47 h', '2 days'])
})
