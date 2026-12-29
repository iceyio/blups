// types from src/world.rs, src/store.rs and src/web.rs. times are unix ms, sizes are bytes
export type Face = 'happy' | 'sleepy' | 'stuffed' | 'fellOver'
export type Presence = 'running' | 'stopped' | 'fallen'
export type Problem =
  | { kind: 'fellOver' | 'nearLimit' | 'unhealthy'; container: string }
  | { kind: 'notAnswering' | 'machineTight' | 'slow' | 'ramJump' }

export type Speed = {
  state: 'noUrl' | 'unproven' | 'learning' | 'fine' | 'slow' | 'down'
  ms: number | null
  usual: number | null
  url: string | null
  guessed: boolean
  guess: string | null
}

export type ContainerNow = {
  id: string
  name: string
  mem: number
  cpu: number
  limit: number | null
  state: 'running' | 'paused' | 'restarting' | 'exited' | 'created' | 'dead'
  exitCode: number | null
  logDriver: string
  started: number | null
}

export type ProjectNow = {
  key: string
  name: string
  color: number
  mem: number
  cpu: number
  face: Face
  presence: Presence
  problems: Problem[]
  speed: Speed
  // [when, ram before]
  wasMem: [number, number] | null
  marker: number | null
  containers: ContainerNow[]
}

export type Host = { memTotal: number; memAvailable: number; cpuPct: number; diskPct: number; booted: number | null }

export type Snapshot = {
  at: number
  dockerOk: boolean
  memKnown: boolean
  headline: string
  host: Host
  systemMem: number
  projects: ProjectNow[]
}

export type Minute = { at: number; mem: number; cpu: number; ms: number | null; slow: boolean }
export type History = Record<string, Minute[]>
export type LogLine = { at: number; container: string; err: boolean; text: string; cut: boolean }
// `more`: there are newer lines
export type Logs = { lines: LogLine[]; unreadable: { container: string; driver: string }[]; more: boolean }

export type Incident = {
  id: number
  project: string
  kind: 'crash' | 'notAnswering' | 'slow' | 'ramJump'
  start: number
  end: number | null
  count: number
  container: string | null
  exitCode: number | null
  oom: boolean
  read: boolean
  before: Minute[]
  lines: LogLine[]
}

export type Check = { at: number; ms: number | null; status: number | null; guessed: boolean }
export type Change = { name?: string | null; url?: string | null; color?: number | null; hidden?: boolean | null }
export type Elsewhere = { key: string; name: string; hidden: boolean; gone: boolean }
export type Session = 'setup' | 'login' | 'ok'

// `status` 0 = no response
export class Failed extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message)
  }
}

async function ask<T>(method: string, path: string, body?: unknown): Promise<T> {
  const init: RequestInit = { method }
  if (body !== undefined) {
    init.headers = { 'Content-Type': 'application/json' }
    init.body = JSON.stringify(body)
  }
  let answer: Response
  try {
    answer = await fetch(`/api${path}`, init)
  } catch {
    throw new Failed(0, "can't reach the server. try again.")
  }
  if (!answer.ok) {
    const said = await answer.json().catch(() => null)
    throw new Failed(answer.status, said?.error ?? 'something went wrong. try again.')
  }
  return answer.status === 204 ? (undefined as T) : answer.json()
}

const of = (key: string) => `/projects/${encodeURIComponent(key)}`

export const api = {
  session: () => ask<{ state: Session }>('GET', '/session'),
  setup: (password: string) => ask<{ state: Session }>('POST', '/setup', { password }),
  login: (password: string) => ask<{ state: Session }>('POST', '/login', { password }),
  password: (current: string, password: string) => ask<void>('POST', '/password', { current, password }),
  logout: () => ask<void>('POST', '/logout'),
  history: () => ask<History>('GET', '/history'),
  logs: (key: string, range: { around?: number; from?: number; before?: number } = {}) => {
    const query = Object.entries(range).map(([name, value]) => `${name}=${value}`)
    return ask<Logs>('GET', `${of(key)}/logs${query.length ? `?${query.join('&')}` : ''}`)
  },
  incidents: (key: string) => ask<Incident[]>('GET', `${of(key)}/incidents`),
  incident: (id: number) => ask<Incident>('GET', `/incidents/${id}`),
  read: (id: number) => ask<void>('POST', `/incidents/${id}/read`),
  change: (key: string, change: Change) => ask<{ check: Check | null }>('PATCH', of(key), change),
  dismiss: (key: string) => ask<void>('POST', `${of(key)}/dismiss`),
  elsewhere: () => ask<Elsewhere[]>('GET', '/elsewhere'),
}
