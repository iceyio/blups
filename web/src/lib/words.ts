// all the text about a project
import type { Check, Incident, Problem, ProjectNow, Speed } from './api'
import { bytes, clock, since } from './format'
import type { Alert } from './toasts.svelte'

const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec']

// adds the day if it's not today
export function when(ms: number, now: number): string {
  const date = new Date(ms)
  const today = date.toDateString() === new Date(now).toDateString()
  return today ? clock(ms) : `${date.getDate()} ${MONTHS[date.getMonth()]}, ${clock(ms)}`
}

// `gitea-web-1` -> `web`
export function short(container: string, key: string): string {
  if (!container.startsWith(`${key}-`) && !container.startsWith(`${key}_`)) return container
  const rest = container.slice(key.length + 1)
  return /^\d+$/.test(rest) ? container : rest.replace(/[-_]1$/, '')
}

export function speed({ state, ms }: Speed): string {
  if (state === 'down') return 'down'
  return ms === null || state === 'noUrl' || state === 'unproven' ? '—' : `${ms} ms`
}

export function ram({ presence, mem }: ProjectNow, known: boolean): string {
  if (presence === 'stopped') return 'stopped'
  if (presence === 'fallen') return 'gone'
  return known ? bytes(mem) : '—'
}

function wrong(problem: Problem, key: string): string | null {
  switch (problem.kind) {
    case 'fellOver':
      return `${short(problem.container, key)} crashed.`
    case 'nearLimit':
      return `${short(problem.container, key)} is near its memory limit.`
    case 'unhealthy':
      return `${short(problem.container, key)}'s health check is failing.`
    case 'machineTight':
      return 'the machine is running out of ram.'
    default:
      return null // already in the stats
  }
}

export type Stat = { label: string; value: string; normal: string | null; bad: boolean }

export function stats({ presence, mem, wasMem, speed, containers }: ProjectNow, now: number, known = true): Stat[] {
  if (presence !== 'running') return []
  const { state, ms, usual } = speed
  const slow = state === 'slow'
  const list: Stat[] = []
  if (known) list.push({ label: 'ram', value: bytes(mem), normal: wasMem && bytes(wasMem[1]), bad: wasMem !== null })
  if (state === 'down') list.push({ label: 'response', value: 'down', normal: null, bad: true })
  else if (ms !== null && state !== 'noUrl' && state !== 'unproven') {
    list.push({ label: 'response', value: `${ms} ms`, normal: slow ? `${usual} ms` : null, bad: slow })
  }
  // latest start, so restart loops are visible
  const starts = containers.flatMap(({ state, started }) => (state === 'running' && started !== null ? [started] : []))
  if (starts.length) list.push({ label: 'uptime', value: since(Math.max(...starts), now), normal: null, bad: false })
  return list
}

export function facts({ key, presence, problems }: ProjectNow): string[] {
  const sentences = problems.map((problem) => wrong(problem, key)).filter((words) => words !== null)
  return presence === 'stopped' ? ['stopped.', ...sentences] : sentences
}

const BEGAN = { slow: 'responses got slow', ramJump: 'ram use went above normal', notAnswering: 'stopped responding' }

export function news({ project, kind, container }: Alert): string {
  if (kind !== 'crash') return BEGAN[kind]
  return container ? `${short(container, project.key)} crashed` : 'crashed'
}

function crash({ exitCode, oom }: Incident): string {
  if (oom) return 'ran out of memory'
  return exitCode === null ? 'crashed' : `exited with code ${exitCode}`
}

export function mark(incident: Incident, now: number): string {
  const label = incident.kind === 'crash' ? crash(incident) : BEGAN[incident.kind]
  return `${when(incident.start, now)}, ${label}`
}

export function trouble(incident: Incident, now: number): string {
  const { kind, start, end, count, container, project } = incident
  const at = when(start, now)
  if (kind === 'crash') {
    const service = container === null ? '' : `${short(container, project)} `
    return `${at}, ${service}${crash(incident)}${count > 1 ? `, ${count} times` : ''}`
  }
  const label = { slow: 'slow responses', ramJump: 'high ram use', notAnswering: 'not responding' }[kind]
  if (end === null) return `${at}, ${label}, ongoing`
  const minutes = Math.floor((end - start) / 60_000)
  const [amount, unit] = minutes < 120 ? [minutes, 'minute'] : [Math.floor(minutes / 60), 'hour']
  return `${at}, ${label} for ${amount < 1 ? 'less than a minute' : `${amount} ${unit}${amount === 1 ? '' : 's'}`}`
}

export function answered({ ms, status }: Check): string {
  if (ms !== null) return `it answered in ${ms} ms.`
  if (status !== null) return `it answered with an error (${status}).`
  return "it didn't answer. blups has to be able to reach it from where it runs."
}
