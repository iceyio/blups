// server mocks for tests
import { Encoder } from 'cbor-x'
import { vi } from 'vitest'
import type { ProjectNow, Snapshot } from './api'

export const project = (key: string, mem: number, more: Partial<ProjectNow> = {}): ProjectNow => ({
  key,
  name: key,
  color: 0,
  mem,
  cpu: 1,
  face: 'happy',
  presence: 'running',
  problems: [],
  speed: { state: 'fine', ms: 90, usual: 88, url: 'http://a/', guessed: false, guess: null },
  wasMem: null,
  marker: null,
  containers: [],
  ...more,
})

export const snapshot = (projects: ProjectNow[], more: Partial<Snapshot> = {}): Snapshot => ({
  at: 1,
  dockerOk: true,
  memKnown: true,
  headline: "everyone's comfy.",
  host: { memTotal: 4e9, memAvailable: 2e9, cpuPct: 12, diskPct: 61 },
  systemMem: 340e6,
  projects,
  ...more,
})

export class FakeSocket extends EventTarget {
  static all: FakeSocket[] = []
  binaryType = ''
  closed = false
  constructor(readonly url: string) {
    super()
    FakeSocket.all.push(this)
  }
  close() {
    this.closed = true
  }
  open() {
    this.dispatchEvent(new Event('open'))
  }
  say(value: unknown) {
    const bytes = Uint8Array.from(new Encoder({ useRecords: false }).encode(value))
    this.dispatchEvent(new MessageEvent('message', { data: bytes.buffer }))
  }
  drop() {
    this.dispatchEvent(new Event('close'))
  }
}

// mocks `fetch` and records the calls
export function serve(routes: Record<string, unknown>) {
  const asked: { route: string; body: unknown }[] = []
  FakeSocket.all = []
  vi.stubGlobal('WebSocket', FakeSocket)
  vi.stubGlobal('fetch', async (path: string, init: RequestInit = {}) => {
    const route = `${init.method ?? 'GET'} ${path}`
    asked.push({ route, body: init.body ? JSON.parse(init.body as string) : undefined })
    const answer = routes[route]
    if (answer === undefined) throw new TypeError('failed to fetch')
    if (answer instanceof Response) return answer.clone()
    return Response.json(answer)
  })
  return asked
}

export const refuse = (status: number, error: string) => Response.json({ error }, { status })
