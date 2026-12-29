import { api, type LogLine, type Logs } from './api'
import { decode, socketTo } from './live.svelte'

const MAX_LINES = 5000
// ms, busy projects send a lot of messages
const DRAW_EVERY = 200
const RETRY_AFTER = 3000

export type Row = LogLine & { id: number }

// what the feed needs from the scrolling list
type View = {
  isAtEnd: () => boolean
  onAppend: () => void
  // changes the lines without moving what's on screen
  holdPosition: (change: () => void) => Promise<void>
}

type LoadOptions = {
  around?: number
  gone: boolean
  // saved lines, if docker's logs don't go back far enough
  savedLines?: (found: LogLine[]) => Promise<LogLine[]>
}

const byTime = (a: LogLine, b: LogLine) => a.at - b.at

export class LogFeed {
  lines = $state.raw<Row[]>([])
  unreadable = $state.raw<Logs['unreadable']>([])
  error = $state('')
  busy = $state(true)
  loadingMore = $state(false)
  // there are newer lines we haven't loaded, so don't append live ones
  paused = $state(false)
  hasOlder = $state(false)

  #projectKey: string
  #view: View
  #nextId = 0
  #pending: LogLine[] = []
  #drawTimer: ReturnType<typeof setTimeout> | undefined
  #retryTimer: ReturnType<typeof setTimeout> | undefined
  #socket: WebSocket | undefined
  #closed = false

  constructor(projectKey: string, view: View) {
    this.#projectKey = projectKey
    this.#view = view
  }

  // false if there is nothing new to show
  async load({ around, gone, savedLines }: LoadOptions): Promise<boolean> {
    this.busy = true
    this.error = ''
    this.paused = false
    try {
      const empty: Logs = { lines: [], unreadable: [], more: false }
      const found = gone ? empty : await api.logs(this.#projectKey, around === undefined ? {} : { around })
      const saved = around !== undefined || !found.lines.length ? await savedLines?.(found.lines) : undefined
      if (this.#closed) return false
      this.lines = this.#number(found.lines)
      if (saved?.length) this.lines = [...this.#withoutKnown(saved), ...this.lines].sort(byTime)
      this.paused = found.more
      this.unreadable = found.unreadable
      this.hasOlder = found.lines.length > 0
    } catch (failed) {
      if (!this.#closed) this.error = (failed as Error).message
      return false
    } finally {
      this.busy = false
    }
    if (!this.paused && !gone) this.#follow()
    return true
  }

  async loadOlder() {
    if (this.loadingMore || !this.hasOlder || !this.lines.length) return
    this.loadingMore = true
    try {
      const { at } = this.lines[0]
      const found = (await api.logs(this.#projectKey, { before: at + 1 })).lines
      let added = this.#withoutKnown(found)
      // more lines in 1ms than one response holds. a single one is the line we already have
      if (!added.length && found.length > 1) added = this.#withoutKnown((await api.logs(this.#projectKey, { before: at })).lines)
      if (this.#closed) return
      this.hasOlder = added.length > 0
      const lines = [...added, ...this.lines]
      if (lines.length > MAX_LINES) this.#pause()
      await this.#view.holdPosition(() => (this.lines = lines.slice(0, MAX_LINES)))
    } catch {
      // retries on the next scroll
    } finally {
      this.loadingMore = false
    }
  }

  // false if nothing was loaded
  async loadNewer(): Promise<boolean> {
    const last = this.lines.at(-1)
    if (this.loadingMore || !this.paused || !last) return false
    this.loadingMore = true
    try {
      let found = await api.logs(this.#projectKey, { from: last.at })
      let added = this.#withoutKnown(found.lines)
      if (!added.length && found.more) {
        // more lines in 1ms than one response holds
        found = await api.logs(this.#projectKey, { from: last.at + 1 })
        added = this.#withoutKnown(found.lines)
      }
      // user may have jumped to the end by now
      if (this.#closed || last !== this.lines.at(-1)) return false
      const rest = this.lines.slice(Math.max(0, this.lines.length + added.length - MAX_LINES))
      if (rest.length < this.lines.length) {
        this.hasOlder = true
        await this.#view.holdPosition(() => (this.lines = rest))
        if (this.#closed) return false
      }
      this.lines = [...rest, ...added]
      this.paused = found.more
      if (!this.paused) this.#follow()
      return true
    } catch {
      // retries on the next scroll
      return false
    } finally {
      this.loadingMore = false
    }
  }

  reconnect() {
    if (this.#socket && !this.paused) this.#follow()
  }

  close() {
    this.#closed = true
    clearTimeout(this.#retryTimer)
    clearTimeout(this.#drawTimer)
    this.#socket?.close()
  }

  #number(lines: LogLine[]): Row[] {
    return lines.map((line) => ({ ...line, id: this.#nextId++ }))
  }

  // requests overlap by 1ms, so drop duplicates
  #withoutKnown(lines: LogLine[]): Row[] {
    const identity = (line: LogLine) => `${line.at} ${line.container} ${line.text}`
    const from = Math.min(...lines.map((line) => line.at))
    const to = Math.max(...lines.map((line) => line.at))
    const known = new Set(this.lines.filter((line) => line.at >= from && line.at <= to).map(identity))
    return this.#number(lines.filter((line) => !known.has(identity(line))))
  }

  #follow() {
    clearTimeout(this.#retryTimer)
    this.#socket?.close()
    this.#pending = []
    const from = this.lines.at(-1)?.at
    const socket = socketTo(`/projects/${encodeURIComponent(this.#projectKey)}/logs/live${from === undefined ? '' : `?from=${from}`}`)
    this.#socket = socket
    socket.addEventListener('message', ({ data }) => {
      if (socket === this.#socket) this.#receive(decode<LogLine[]>(data))
    })
    socket.addEventListener('close', () => {
      if (socket === this.#socket && !this.#closed && !this.paused) this.#retryTimer = setTimeout(() => this.#follow(), RETRY_AFTER)
    })
  }

  #receive(lines: LogLine[]) {
    this.#pending = [...this.#pending, ...lines].slice(-MAX_LINES - 1)
    if (!this.#drawTimer) this.#append()
  }

  #append() {
    this.#drawTimer = this.#pending.length ? setTimeout(() => this.#append(), DRAW_EVERY) : undefined
    const added = this.#withoutKnown(this.#pending)
    this.#pending = []
    if (!added.length || this.paused) return
    const lines = [...this.lines, ...added].sort(byTime)
    if (lines.length > MAX_LINES && !this.#view.isAtEnd()) return this.#pause()
    this.lines = lines.slice(-MAX_LINES)
    this.#view.onAppend()
  }

  #pause() {
    this.paused = true
    this.#socket?.close()
  }
}
