import { expect, test } from 'vitest'
import type { Incident, Problem, Speed } from './api'
import { container, project } from './testing'
import { answered, facts, mark, ram, short, speed, trouble, when } from './words'

const today = (hour: number, minute = 0) => new Date(2026, 11, 27, hour, minute).getTime()
const now = today(14, 31)
const at = (state: Speed['state'], ms: number | null = 90, usual: number | null = 88): Speed => ({ state, ms, usual, url: 'http://a/', guessed: false, guess: null })
const incident = (more: Partial<Incident>): Incident => ({
  id: 1, project: 'gitea', kind: 'slow', start: today(14, 2), end: null, count: 1, container: null, exitCode: null, oom: false, before: [], lines: [], ...more,
})

test('facts', () => {
  const slow = project('gitea', 1.4e9, { wasMem: [today(14), 5.4e8], speed: at('slow', 810, 90), problems: [{ kind: 'slow' }, { kind: 'ramJump' }] })
  expect(facts(slow, now)).toBe('1.4 GB, up from 540 MB at 14:00. 810 ms, usually 90.')
  expect(facts(project('discourse', 2.4e8, { speed: at('learning', 45, null) }), now)).toBe("240 MB. 45 ms, still learning what's normal.")
  expect(facts(project('discourse', 2.4e8, { speed: at('noUrl', null, null) }), now)).toBe('240 MB.')
  expect(facts(project('discourse', 2.4e8, { speed: at('unproven', null, null) }), now)).toBe('240 MB.')
  expect(facts(project('discourse', 2.4e8, { speed: at('fine', null, 45) }), now)).toBe('240 MB.')
  expect(facts(project('discourse', 2.4e8, { speed: at('down', null, 45) }), now)).toBe('240 MB. its url is not answering.')
})

test('facts name what is wrong', () => {
  const problems: Problem[] = [
    { kind: 'fellOver', container: 'gitea-worker-1' }, { kind: 'nearLimit', container: 'gitea-db-1' }, { kind: 'unhealthy', container: 'gitea-web-1' }, { kind: 'machineTight' },
  ]
  expect(facts(project('gitea', 5e8, { problems, speed: at('noUrl') }), now)).toBe(
    "500 MB. worker fell over. db is almost at its memory limit. web's health check is failing. the machine is running out of ram.",
  )
  const off = { speed: at('noUrl'), containers: [container('off-web-1', { state: 'exited', exitCode: 137, mem: 0 })] }
  expect(facts(project('off', 0, { presence: 'stopped', ...off }), now)).toBe('stopped.')
  expect(facts(project('off', 0, { presence: 'fallen', problems: [{ kind: 'fellOver', container: 'off-web-1' }], ...off }), now)).toBe('web fell over.')
})

test('columns of the list', () => {
  expect([at('slow', 810), at('down', null), at('noUrl', null), at('unproven', 12), at('learning', 5), at('fine', null)].map(speed)).toEqual(['810 ms', 'down', '—', '—', '5 ms', '—'])
  expect([project('a', 5e8), project('a', 0, { presence: 'stopped' }), project('a', 0, { presence: 'fallen' })].map((p) => ram(p, true))).toEqual(['500 MB', 'stopped', 'gone'])
  expect(ram(project('a', 0), false)).toBe('—')
})

test('short container names', () => {
  expect(['gitea-web-1', 'gitea-web-2', 'gitea', 'other', 'gitea-1', 'gitea_db_1'].map((name) => short(name, 'gitea'))).toEqual(['web', 'web-2', 'gitea', 'other', 'gitea-1', 'db'])
})

test('marks', () => {
  const marks: [Partial<Incident>, string][] = [
    [{ kind: 'slow' }, '14:02, this is where it got slow'],
    [{ kind: 'ramJump' }, '14:02, this is where it started eating'],
    [{ kind: 'notAnswering' }, '14:02, this is where it stopped answering'],
    [{ kind: 'crash', exitCode: 1 }, '14:02, exited with code 1'],
    [{ kind: 'crash', exitCode: 137, oom: true }, '14:02, ran out of memory'],
    [{ kind: 'crash' }, '14:02, fell over'],
  ]
  for (const [more, text] of marks) expect(mark(incident(more), now)).toBe(text)
  expect(mark(incident({ start: today(14, 2) - 86_400_000 }), now)).toBe('26 dec, 14:02, this is where it got slow')
})

test('earlier trouble', () => {
  const rows: [Partial<Incident>, string][] = [
    [{ end: today(14, 14) }, '14:02, got slow for 12 minutes'],
    [{ end: null, kind: 'ramJump' }, '14:02, started eating, still going'],
    [{ kind: 'notAnswering', end: today(14, 2) + 20_000 }, '14:02, stopped answering for less than a minute'],
    [{ kind: 'crash', container: 'gitea-worker-1', exitCode: 1, count: 3, end: now }, '14:02, worker exited with code 1, 3 times'],
    [{ kind: 'crash', container: 'gitea-worker-1', oom: true, end: now }, '14:02, worker ran out of memory'],
  ]
  for (const [more, text] of rows) expect(trouble(incident(more), now)).toBe(text)
})

test('when', () => {
  expect([today(9, 5), today(9, 5) - 86_400_000 * 3].map((ms) => when(ms, now))).toEqual(['09:05', '24 dec, 09:05'])
})

test('what a new url did', () => {
  const check = { at: now, guessed: false }
  expect(answered({ ...check, ms: 120, status: 200 })).toBe('it answered in 120 ms.')
  expect(answered({ ...check, ms: null, status: 502 })).toBe('it answered with an error (502).')
  expect(answered({ ...check, ms: null, status: null })).toBe("it didn't answer. blups has to be able to reach it from where it runs.")
})
