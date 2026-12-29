import { expect, test } from 'vitest'
import { arrange, fit, LITTLE, marks, roomy } from './draw'
import { MIN_AREA } from './pack'
import { project, snapshot } from '../testing'

const GB = 1e9

test.each([
  [4 * GB, [1, 2, 3]],
  [4.1 * GB, [1, 2, 3]],
  [2 * GB, [0.5, 1, 1.5]],
  [8.3 * GB, [2, 4, 6, 8]],
  [64 * GB, [16, 32, 48]],
  [250 * GB, [64, 128, 192]],
  [1 * GB, [0.5]],
  [0, []],
])('marks for %d bytes', (total, expected) => {
  expect(marks(total).map((mark) => mark / GB)).toEqual(expected)
})

test('long names fit', () => {
  const measure = (text: string) => [...text].length * 8
  expect(fit('gitea', 100, measure)).toBe('gitea')
  expect(fit('x'.repeat(80), 100, measure)).toBe('x'.repeat(11) + '…')
  expect(fit('日本語🫙🫙🫙', 40, measure)).toBe('日本語🫙…')
  expect(fit('gitea', 3, measure)).toBe('…')
})

test('a jelly is as big as its RAM', () => {
  const { jellies, floor } = arrange(snapshot([project('gitea', 1e9)]), 600, 800)
  expect(jellies).toEqual([{ key: 'gitea', area: 600 * 800 / 4, slack: 1.05 }])
  expect(floor).toBeCloseTo(800 - (340 / 4000) * 800)
})

test('faces and outlines have their own shapes', () => {
  const { jellies, looks } = arrange(
    snapshot([
      project('sleepy', 5e8, { face: 'sleepy' }),
      project('stuffed', 5e8, { face: 'stuffed' }),
      project('crashed', 5e8, { face: 'fellOver', problems: [{ kind: 'notAnswering' }] }),
      project('gone', 0, { face: 'fellOver', presence: 'fallen', problems: [{ kind: 'fellOver', container: 'gone' }] }),
      project('off', 0, { presence: 'stopped' }),
    ]),
    600,
    800,
  )
  expect(jellies.map((jelly) => jelly.slack)).toEqual([1.17, 1.05, 1.3, 1.3, 1.05])
  expect(jellies.every((jelly) => jelly.area >= MIN_AREA)).toBe(true)
  expect(jellies.map(({ key }) => looks.get(key)!.outline)).toEqual([false, false, false, true, true])
})

test('little ones share a jelly', () => {
  const many = Array.from({ length: 12 }, (_, n) => project(`tiny-${n}`, 1e6))
  const { jellies, looks } = arrange(snapshot([project('gitea', 2e8), ...many]), 600, 800)
  expect(jellies.map((jelly) => jelly.key)).toEqual(['gitea', LITTLE])
  expect(looks.get(LITTLE)).toMatchObject({ name: '12 little ones', keys: many.map((p) => p.key) })
})

test('stopped projects keep their own outline, however many there are', () => {
  const off = Array.from({ length: 40 }, (_, n) => project(`off-${n}`, 0, { presence: 'stopped' }))
  const { jellies, looks } = arrange(snapshot([project('gitea', 1e9), ...off]), 600, 800)
  expect([jellies.length, looks.has(LITTLE)]).toEqual([41, false])
  expect(jellies.slice(1).reduce((sum, jelly) => sum + jelly.area, 0)).toBeLessThan(600 * 800 * 0.25)
})

test('no total does not divide by zero', () => {
  const { jellies } = arrange(snapshot([project('gitea', 1e9)], { host: { memTotal: 0, memAvailable: 0, cpuPct: 0, diskPct: 0, booted: null } }), 600, 800)
  expect(Number.isFinite(jellies[0].area)).toBe(true)
})

test('the free RAM does not come and go while jellies wobble', () => {
  const host = { memTotal: 4e9, memAvailable: 1.3e9, cpuPct: 0, diskPct: 0, booted: null }
  const top = (y: number, settled: boolean) => ({ settled, bodies: [{ key: 'gitea', area: 1, slack: 1, points: [{ x: 0, y, px: 0, py: y }] }] })
  expect([roomy(top(200, false), host, null), roomy(top(50, false), host, null)]).toEqual([true, false])
  expect([roomy(top(50, false), host, true), roomy(top(200, false), host, false)], 'it waits until they rest').toEqual([true, false])
  expect([roomy(top(90, true), host, true), roomy(top(90, true), host, false)]).toEqual([true, false])
  expect([roomy(top(50, true), host, true), roomy(top(200, true), host, false)]).toEqual([false, true])
  expect(roomy(top(200, true), { ...host, memAvailable: 0.5e9 }, true)).toBe(false)
})
