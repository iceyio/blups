// types from src/world.rs, src/model.rs and src/web.rs. times are unix ms, sizes are bytes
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
  state: 'running' | 'paused' | 'restarting' | 'exited' | 'created' | 'dead'
  exitCode: number | null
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
  diskLow: boolean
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
  lines: LogLine[]
}

export type Check = { at: number; ms: number | null; status: number | null; guessed: boolean }
export type Change = { name?: string | null; url?: string | null; color?: number | null; hidden?: boolean | null }
export type Elsewhere = { key: string; name: string; hidden: boolean; gone: boolean }
export type Session = 'setup' | 'login' | 'ok'

export type NotifySecurity = 'starttls' | 'tls' | 'none'
export type NotifyChannel = 'discord' | 'telegram' | 'email'
export type NotificationConfig = {
  recoveries: boolean
  discord: { enabled: boolean; webhookUrl: string | null; hasWebhookUrl: boolean }
  telegram: { enabled: boolean; botToken: string | null; hasBotToken: boolean; chatId: string }
  email: {
    enabled: boolean
    host: string
    port: number
    security: NotifySecurity
    username: string
    password: string | null
    hasPassword: boolean
    from: string
    to: string
  }
}
export type NotificationUpdate = {
  recoveries?: boolean
  discord?: { enabled?: boolean; webhookUrl?: string | null }
  telegram?: { enabled?: boolean; botToken?: string | null; chatId?: string }
  email?: {
    enabled?: boolean
    host?: string
    port?: number
    security?: NotifySecurity
    username?: string
    password?: string | null
    from?: string
    to?: string
  }
}
export type NotifyTestResult = { channel: NotifyChannel; ok: boolean; error: string | null }

// `status` 0 = no response
export class Failed extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message)
  }
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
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

const projectPath = (key: string) => `/projects/${encodeURIComponent(key)}`

export const api = {
  session: () => request<{ state: Session }>('GET', '/session'),
  setup: (password: string) => request<{ state: Session }>('POST', '/setup', { password }),
  login: (password: string) => request<{ state: Session }>('POST', '/login', { password }),
  password: (current: string, password: string) => request<void>('POST', '/password', { current, password }),
  logout: () => request<void>('POST', '/logout'),
  history: () => request<History>('GET', '/history'),
  logs: (key: string, range: { around?: number; from?: number; before?: number } = {}) => {
    const query = Object.entries(range).map(([name, value]) => `${name}=${value}`)
    return request<Logs>('GET', `${projectPath(key)}/logs${query.length ? `?${query.join('&')}` : ''}`)
  },
  incidents: (key: string) => request<Incident[]>('GET', `${projectPath(key)}/incidents`),
  incident: (id: number) => request<Incident>('GET', `/incidents/${id}`),
  read: (id: number) => request<void>('POST', `/incidents/${id}/read`),
  change: (key: string, change: Change) => request<{ check: Check | null }>('PATCH', projectPath(key), change),
  dismiss: (key: string) => request<void>('POST', `${projectPath(key)}/dismiss`),
  elsewhere: () => request<Elsewhere[]>('GET', '/elsewhere'),
  notifications: () => request<NotificationConfig>('GET', '/notifications'),
  saveNotifications: (update: NotificationUpdate) => request<NotificationConfig>('PATCH', '/notifications', update),
  testNotifications: (channel?: NotifyChannel) =>
    request<{ results: NotifyTestResult[] }>('POST', '/notifications/test', channel ? { channel } : {}),
}
