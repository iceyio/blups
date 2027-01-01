// this build doesn't use `eval`, the csp blocks it
import { Decoder } from 'cbor-x/decode-no-eval'
import { api, Failed, type History, type Snapshot } from './api'
import { HOURS_3 } from './spark'

const LONGEST_WAIT = 15_000
// after this long in the background the connection may be dead
const LONG_NAP = 30_000

// server sends 64-bit ints, ours all fit in 2^53
const options: ConstructorParameters<typeof Decoder>[0] & { int64AsNumber: true } = {
  useRecords: false,
  mapsAsObjects: true,
  int64AsNumber: true,
}
const decoder = new Decoder(options)

export const decode = <T>(data: ArrayBuffer): T => decoder.decode(new Uint8Array(data))

export const socketTo = (path: string): WebSocket => {
  const url = new URL(`/api${path}`, location.href)
  url.protocol = url.protocol.replace('http', 'ws')
  const socket = new WebSocket(url)
  socket.binaryType = 'arraybuffer'
  return socket
}

class Live {
  // keeps the last value while disconnected
  snapshot = $state.raw<Snapshot | null>(null)
  history = $state.raw<History>({})
  connected = $state(true)
  // goes up on every connect so others can restart
  opened = $state(0)

  start(signedOut: () => void): () => void {
    let running = true
    let attempt = 0
    let wait = 1000
    let timer: ReturnType<typeof setTimeout> | undefined
    let socket: WebSocket | undefined
    let hiddenAt = Infinity

    const lost = () => {
      this.connected = false
      timer = setTimeout(connect, wait)
      wait = Math.min(wait * 2, LONGEST_WAIT)
    }
    const connect = async () => {
      clearTimeout(timer)
      // ignore older attempts
      const mine = ++attempt
      const current = () => running && mine === attempt
      socket?.close()
      try {
        // a refused websocket doesn't say why, so ask first
        const history = await api.history()
        if (!current()) return
        this.history = history
      } catch (error) {
        if (!current()) return
        if (error instanceof Failed && error.status === 401) return signedOut()
        return lost()
      }
      socket = socketTo('/live')
      socket.addEventListener('open', () => {
        if (!current()) return
        this.connected = true
        this.opened++
        wait = 1000
      })
      socket.addEventListener('message', ({ data }) => {
        if (!current()) return
        this.snapshot = decode<Snapshot>(data)
        const late = this.snapshot.projects.some(({ key }) => !this.history[key])
        this.#remember(this.snapshot)
        // a project that was hidden or down may have history
        if (late) api.history().then((history) => current() && (this.history = { ...this.history, ...history }), () => {})
      })
      socket.addEventListener('close', () => {
        if (current()) lost()
      })
    }
    const seen = () => {
      if (document.visibilityState === 'hidden') {
        hiddenAt = Date.now()
      } else if (!this.connected || Date.now() - hiddenAt > LONG_NAP) {
        connect()
      }
    }

    document.addEventListener('visibilitychange', seen)
    connect()
    return () => {
      running = false
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', seen)
      socket?.close()
      this.snapshot = null
      this.history = {}
      this.connected = true
    }
  }

  // appends one reading per minute
  #remember({ at, projects }: Snapshot) {
    const due = projects.filter(
      ({ key, presence }) => presence === 'running' && at - (this.history[key]?.at(-1)?.at ?? -Infinity) >= 60_000,
    )
    if (!due.length) return
    const history = { ...this.history }
    for (const { key, mem, cpu, speed } of due) {
      const minute = { at, mem, cpu, ms: speed.ms, slow: speed.state === 'slow' }
      history[key] = [...(history[key] ?? []).filter((old) => old.at >= at - HOURS_3), minute]
    }
    this.history = history
  }
}

export const live = new Live()
