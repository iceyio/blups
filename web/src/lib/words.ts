// all the text about a project
import type { Check, Incident, Problem, ProjectNow, Speed } from './api'
import { bytes, clock } from './format'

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
      return `${short(problem.container, key)} fell over.`
    case 'nearLimit':
      return `${short(problem.container, key)} is almost at its memory limit.`
    case 'unhealthy':
      return `${short(problem.container, key)}'s health check is failing.`
    case 'machineTight':
      return 'the machine is running out of ram.'
    default:
      return null // already in the stats
  }
}

export function facts(project: ProjectNow, now: number, known = true): string {
  const { key, presence, wasMem, problems } = project
  const said: string[] = []
  if (presence === 'running' && known) {
    const before = wasMem ? `, up from ${bytes(wasMem[1])} at ${when(wasMem[0], now)}` : ''
    said.push(`${bytes(project.mem)}${before}.`)
  }
  if (presence === 'stopped') said.push('stopped.')
  if (presence === 'running') {
    const { state, ms, usual } = project.speed
    if (state === 'down') said.push('its url is not answering.')
    else if (ms !== null && state === 'learning') said.push(`${ms} ms, still learning what's normal.`)
    else if (ms !== null && (state === 'fine' || state === 'slow')) said.push(`${ms} ms, usually ${usual}.`)
  }
  said.push(...problems.map((problem) => wrong(problem, key)).filter((words) => words !== null))
  return said.join(' ')
}

function crash({ exitCode, oom }: Incident): string {
  if (oom) return 'ran out of memory'
  return exitCode === null ? 'fell over' : `exited with code ${exitCode}`
}

export function mark(incident: Incident, now: number): string {
  const what = {
    crash: crash(incident),
    slow: 'this is where it got slow',
    ramJump: 'this is where it started eating',
    notAnswering: 'this is where it stopped answering',
  }[incident.kind]
  return `${when(incident.start, now)}, ${what}`
}

export function trouble(incident: Incident, now: number): string {
  const { kind, start, end, count, container, project } = incident
  const at = when(start, now)
  if (kind === 'crash') {
    const who = container === null ? '' : `${short(container, project)} `
    return `${at}, ${who}${crash(incident)}${count > 1 ? `, ${count} times` : ''}`
  }
  const what = { slow: 'got slow', ramJump: 'started eating', notAnswering: 'stopped answering' }[kind]
  if (end === null) return `${at}, ${what}, still going`
  const minutes = Math.floor((end - start) / 60_000)
  const [amount, unit] = minutes < 120 ? [minutes, 'minute'] : [Math.floor(minutes / 60), 'hour']
  return `${at}, ${what} for ${amount < 1 ? 'less than a minute' : `${amount} ${unit}${amount === 1 ? '' : 's'}`}`
}

export function answered({ ms, status }: Check): string {
  if (ms !== null) return `it answered in ${ms} ms.`
  if (status !== null) return `it answered with an error (${status}).`
  return "it didn't answer. blups has to be able to reach it from where it runs."
}
