// server mocks for tests
import { Encoder } from 'cbor-x'
import { vi } from 'vitest'
import type { ContainerNow, ProjectNow, Snapshot } from './api'

// jsdom can't scroll
HTMLElement.prototype.scrollIntoView ??= () => {}
// or show popovers
HTMLElement.prototype.hidePopover ??= () => {}
HTMLDialogElement.prototype.showModal ??= function () {
  this.open = true
}
HTMLDialogElement.prototype.close ??= function () {
  this.open = false
  this.dispatchEvent(new Event('close'))
}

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

export const container = (name: string, more: Partial<ContainerNow> = {}): ContainerNow => ({
  id: name,
  name,
  mem: 1e8,
  cpu: 1,
  limit: null,
  state: 'running',
  exitCode: null,
  logDriver: 'json-file',
  started: null,
  ...more,
})

export const snapshot = (projects: ProjectNow[], more: Partial<Snapshot> = {}): Snapshot => ({
  at: 1,
  dockerOk: true,
  memKnown: true,
  headline: "no problems detected.",
  host: { memTotal: 4e9, memAvailable: 2e9, cpuPct: 12, diskPct: 61, booted: null },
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

// mocks `fetch` and records the calls. promises answer when they resolve
export function serve(routes: Record<string, unknown>) {
  const asked: { route: string; body: unknown }[] = []
  FakeSocket.all = []
  vi.stubGlobal('WebSocket', FakeSocket)
  vi.stubGlobal('fetch', async (path: string, init: RequestInit = {}) => {
    const route = `${init.method ?? 'GET'} ${path}`
    asked.push({ route, body: init.body ? JSON.parse(init.body as string) : undefined })
    const answer = await routes[route]
    if (answer === undefined) throw new TypeError('failed to fetch')
    if (answer instanceof Response) return answer.clone()
    return Response.json(answer)
  })
  return asked
}

export function later() {
  let resolve!: (answer: unknown) => void
  const promise = new Promise((done) => (resolve = done))
  return { promise, resolve }
}

export const refuse = (status: number, error: string) => Response.json({ error }, { status })

type Text = { text: string; x: number; y: number }

// 586x750 jar that records its text, jsdom has no canvas
export function stubCanvas({ reducedMotion }: { reducedMotion: boolean }) {
  let texts: Text[] = []
  let frames: FrameRequestCallback[] = []
  const known: Record<string, unknown> = {
    clearRect: () => (texts = []),
    fillText: (text: string, x: number, y: number) => texts.push({ text, x, y }),
    measureText: (text: string) => ({ width: [...text].length * 8 }),
  }
  const context = new Proxy(known, { get: (all, name: string) => all[name] ?? (() => {}), set: () => true })
  vi.stubGlobal('Path2D', class {})
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: reducedMotion && query.includes('reduced-motion') }))
  vi.stubGlobal('ResizeObserver', class {
    constructor(readonly changed: () => void) {}
    observe() {
      this.changed()
    }
    disconnect() {}
  })
  vi.stubGlobal('requestAnimationFrame', (frame: FrameRequestCallback) => frames.push(frame))
  vi.stubGlobal('cancelAnimationFrame', () => (frames = []))
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as never)
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(586)
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(750)
  HTMLElement.prototype.setPointerCapture = () => {}
  return {
    all: () => texts,
    texts: () => texts.map(({ text }) => text),
    find: (text: string) => {
      const found = texts.find((drawn) => drawn.text === text)
      if (!found) throw new Error(`no "${text}" in ${JSON.stringify(texts)}`)
      return found
    },
    waiting: () => frames.length,
    run: () => {
      let count = 0
      while (frames.length) {
        const now = frames
        frames = []
        now.forEach((frame) => frame(0))
        if (++count > 2000) throw new Error('it never stops')
      }
      return count
    },
  }
}
