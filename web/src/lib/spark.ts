import type { Minute } from './api'

export const HOURS_3 = 3 * 60 * 60_000
export const WIDTH = 200
export const HEIGHT = 30
// longer gaps are left empty
const HOLE = 5 * 60_000

const round = (n: number) => Math.round(n * 10) / 10

// last 3h as svg polygons, slow parts on top
export function spark(minutes: Minute[], now: number): { all: string[]; slow: string[] } {
  const recent = minutes.filter((minute) => minute.at >= now - HOURS_3 && minute.at <= now)
  const most = Math.max(1, ...recent.map((minute) => minute.mem)) * 1.08
  const x = (at: number) => round(Math.min(1, 1 - (now - at) / HOURS_3) * WIDTH)
  const y = (mem: number) => round(HEIGHT - (mem / most) * HEIGHT)
  const polygon = (part: Minute[]) =>
    [`${x(part[0].at)},${HEIGHT}`, ...part.map(({ at, mem }) => `${x(at)},${y(mem)}`), `${x(part.at(-1)!.at)},${HEIGHT}`].join(' ')

  const all: Minute[][] = []
  const slow: Minute[][] = []
  recent.forEach((minute, n) => {
    const before = recent[n - 1]
    const next = recent[n + 1]
    const joined = before && minute.at - before.at <= HOLE
    if (joined) all.at(-1)!.push(minute)
    else all.push([minute])
    if (!minute.slow) return
    // up to the next reading, so a single slow minute is visible
    const end = next && next.at - minute.at <= HOLE ? next : { ...minute, at: minute.at + 60_000 }
    if (joined && before.slow) slow.at(-1)!.push(end)
    else slow.push([minute, end])
  })
  return { all: all.map(polygon), slow: slow.map(polygon) }
}
