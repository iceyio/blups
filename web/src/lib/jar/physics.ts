// soft body physics. each jelly is a ring of points with fixed edge lengths and pressure (verlet)

export type Point = { x: number; y: number; px: number; py: number }
// `slack`: skin length compared to a circle. 1.05 is round, 1.3 is flat
export type Jelly = { key: string; area: number; slack: number }
export type Body = Jelly & { points: Point[] }
// current values, ease towards `area` and `slack`
type Moving = Body & { nowArea: number; nowSlack: number; box: Box }

export const CORNER = 48
const EDGE = 3
const PASSES = 9
const GRAVITY = 0.32
const TOP_SPEED = 14
// dragging faster than this tunnels through the others
const DRAG_SPEED = 12
const EASE = 0.05
// a step below this speed counts as calm
const CALM = 0.14
const CALM_STEPS = 50
const MOST_STEPS = 420
const CHECK_EVERY = 10
// give up here if a full jar never settles
const MOST_RESCUES = 3
// ram always changes a bit, ignore anything smaller
const WORTH_WAKING = 0.03

// `Math.hypot` is a lot slower
const length = (x: number, y: number) => Math.sqrt(x * x + y * y)
const clamp = (value: number, most: number) => Math.max(-most, Math.min(most, value))

export function shape(points: readonly Point[]): { x: number; y: number; area: number } {
  // relative to the first point for precision
  const { x: ox, y: oy } = points[0]
  let x = 0
  let y = 0
  let twice = 0
  for (let i = 0; i < points.length; i++) {
    const p = points[i]
    const q = points[(i + 1) % points.length]
    const cross = (p.x - ox) * (q.y - oy) - (q.x - ox) * (p.y - oy)
    twice += cross
    x += (p.x + q.x - 2 * ox) * cross
    y += (p.y + q.y - 2 * oy) * cross
  }
  const by = 3 * twice || 1
  return { x: ox + x / by, y: oy + y / by, area: twice / 2 }
}

export type Box = { left: number; right: number; top: number; bottom: number }

export function box(points: readonly Point[]): Box {
  const found = { left: Infinity, right: -Infinity, top: Infinity, bottom: -Infinity }
  for (const { x, y } of points) {
    if (x < found.left) found.left = x
    if (x > found.right) found.right = x
    if (y < found.top) found.top = y
    if (y > found.bottom) found.bottom = y
  }
  return found
}

function contains(points: readonly Point[], x: number, y: number): boolean {
  let inside = false
  for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
    const p = points[i]
    const q = points[j]
    if (p.y > y !== q.y > y && x < ((q.x - p.x) * (y - p.y)) / (q.y - p.y) + p.x) inside = !inside
  }
  return inside
}

const side = (a: Point, b: Point, c: Point) => (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)

export function tangled(points: readonly Point[]): boolean {
  const count = points.length
  for (let i = 0; i < count; i++) {
    const a = points[i]
    const b = points[(i + 1) % count]
    // skip neighbours, they share a point
    for (let j = i + 2; j < count - (i === 0 ? 1 : 0); j++) {
      const c = points[j]
      const d = points[(j + 1) % count]
      if (side(a, b, c) * side(a, b, d) < 0 && side(c, d, a) * side(c, d, b) < 0) return true
    }
  }
  return false
}

function hold(p: Point, q: Point, wanted: number, shrink: number, stretch: number) {
  const dx = q.x - p.x
  const dy = q.y - p.y
  const distance = length(dx, dy) || 1
  const by = ((distance - wanted) / distance) * (distance > wanted ? shrink : stretch)
  p.x += dx * by
  p.y += dy * by
  q.x -= dx * by
  q.y -= dy * by
}

export class JarSim {
  #bodies: Moving[] = []
  #steps = 0
  #calm = 0
  #rescues = 0
  #filled = { width: 0, height: 0 }
  #dragged: { key: string; x: number; y: number } | null = null

  constructor(
    public width: number,
    public height: number,
    public floor: number,
  ) {}

  get bodies(): readonly Body[] {
    return this.#bodies
  }

  get settled(): boolean {
    return this.#calm >= CALM_STEPS || this.#steps >= MOST_STEPS
  }

  // keeps existing bodies, drops new ones in from the top
  set(jellies: Jelly[]) {
    const old = new Map(this.#bodies.map((body) => [body.key, body]))
    const first = old.size === 0
    this.#bodies = jellies.map((jelly) => {
      const body = old.get(jelly.key)
      if (!body) {
        this.#wake()
        return this.#create(jelly)
      }
      if (body.slack !== jelly.slack || Math.abs(jelly.area / body.area - 1) > WORTH_WAKING) {
        body.slack = jelly.slack
        body.area = jelly.area
        this.#wake()
      }
      return body
    })
    if (first) this.#stack()
    else for (const body of this.#bodies) if (!old.has(body.key)) this.#drop(body)
    if (jellies.length < old.size || this.#bodies.some((body) => !old.has(body.key))) this.#wake()
  }

  // call `set` after this, big changes empty the jar
  resize(width: number, height: number, floor: number) {
    if (width === this.width && height === this.height) {
      if (Math.abs(floor - this.floor) < 4) return
    } else {
      // squeezed too far, they'd overlap, so start over
      const { width: w, height: h } = this.#filled
      if ([width / w, height / h].some((change) => change < 0.85 || change > 1.18)) this.#bodies = []
      const [sx, sy] = [width / this.width, height / this.height]
      for (const { points } of this.#bodies) {
        for (const p of points) [p.x, p.y, p.px, p.py] = [p.x * sx, p.y * sy, p.px * sx, p.py * sy]
      }
    }
    Object.assign(this, { width, height, floor })
    this.#wake()
  }

  // one frame, false once settled
  step(): boolean {
    if (this.settled) return false
    // damping goes up over time so a full jar settles too
    const speed = this.#move(Math.max(0.5, 0.965 - Math.max(0, this.#steps - 150) * 0.002))
    this.#pull()
    for (let pass = 0; pass < PASSES; pass++) {
      for (const body of this.#bodies) this.#keepShape(body)
      for (const body of this.#bodies) body.box = box(body.points)
      for (const body of this.#bodies) this.#pushOut(body)
      for (const body of this.#bodies) this.#keepInside(body)
    }
    if (this.#dragged) return true
    this.#steps++
    if (this.#steps % CHECK_EVERY === 0) this.#rescue()
    this.#calm = speed < CALM ? this.#calm + 1 : 0
    return true
  }

  // skips the animation (reduced motion)
  settle() {
    this.#dragged = null
    while (this.step());
  }

  at(x: number, y: number): string | null {
    return this.#bodies.findLast((body) => contains(body.points, x, y))?.key ?? null
  }

  poke(key: string, x: number, y: number) {
    const body = this.#find(key)
    if (!body) return
    const middle = shape(body.points).y
    for (const p of body.points) {
      const distance = length(p.x - x, p.y - y) || 1
      const push = 9 * Math.exp(-distance / 60)
      p.px -= ((p.x - x) / distance) * push
      p.py -= ((p.y - y) / distance) * push
      p.py += p.y < middle ? -3 : 5
    }
    this.#wake()
  }

  drag(key: string, x: number, y: number) {
    this.#dragged = { key, x, y }
    this.#wake()
  }

  drop() {
    this.#dragged = null
  }

  #wake() {
    this.#steps = 0
    this.#calm = 0
    this.#rescues = 0
  }

  // stuck jellies can't get out on their own, drop them in again
  #rescue() {
    if (this.#rescues === MOST_RESCUES) return
    const stuck = this.#bodies.find((body) => {
      if (tangled(body.points)) return true
      const { x, y } = shape(body.points)
      return this.#bodies.some((other) => other !== body && other.area >= body.area && contains(other.points, x, y))
    })
    if (!stuck) return
    this.#rescues++
    this.#drop(stuck)
    this.#steps = 0
    this.#calm = 0
  }

  #find(key: string) {
    return this.#bodies.find((body) => body.key === key)
  }

  #create(jelly: Jelly): Moving {
    const count = Math.min(48, Math.round(12 + Math.sqrt(jelly.area) * 0.095))
    const points = Array.from({ length: count }, () => ({ x: 0, y: 0, px: 0, py: 0 }))
    return { ...jelly, points, nowArea: jelly.area, nowSlack: 1.05, box: box(points) }
  }

  #place(body: Moving, x: number, y: number, radius: number) {
    body.nowArea = Math.PI * radius * radius
    body.points.forEach((p, i) => {
      const angle = (i / body.points.length) * Math.PI * 2
      p.x = p.px = x + Math.cos(angle) * radius
      p.y = p.py = y + Math.sin(angle) * radius
    })
  }

  // rows from the floor up, scaled down until they fit
  #stack() {
    this.#filled = { width: this.width, height: this.height }
    const radius = (body: Moving) => Math.sqrt(body.area / Math.PI)
    for (let scale = 0.95; scale > 0.05; scale *= 0.9) {
      const spots: [Moving, number, number, number][] = []
      let [x, bottom, row] = [EDGE, this.floor - EDGE, 0]
      for (const body of this.#bodies) {
        const r = radius(body) * scale
        if (x > EDGE && x + r * 2 > this.width - EDGE) [x, bottom, row] = [EDGE, bottom - row, 0]
        spots.push([body, x + r, bottom - r, r])
        x += r * 2
        row = Math.max(row, r * 2)
      }
      const widest = Math.max(0, ...this.#bodies.map(radius)) * 2 * scale
      if (bottom - row < CORNER || widest > this.width - EDGE * 2) continue
      for (const [body, cx, cy, r] of spots) this.#place(body, cx, cy, r)
      return
    }
    for (const body of this.#bodies) this.#drop(body)
  }

  // starts small at the emptiest spot on top
  #drop(body: Moving) {
    const others = this.#bodies.filter((other) => other !== body && other.points.some((p) => p.x !== 0))
    let best = { x: this.width / 2, room: -1 }
    for (const part of [0.5, 0.35, 0.65, 0.2, 0.8]) {
      const x = this.width * part
      const tops = others.flatMap(({ points }) => points.filter((p) => Math.abs(p.x - x) < 40).map((p) => p.y))
      const room = Math.min(this.floor, ...tops)
      if (room > best.room + 1) best = { x, room }
    }
    const radius = Math.max(6, Math.min(Math.sqrt(body.area / Math.PI) * 0.6, best.room * 0.4, this.height * 0.1))
    this.#place(body, best.x, EDGE + radius, radius)
  }

  #move(damping: number): number {
    let highest = 0
    for (const body of this.#bodies) {
      body.nowArea += (body.area - body.nowArea) * EASE
      body.nowSlack += (body.slack - body.nowSlack) * EASE
      for (const p of body.points) {
        const vx = (p.x - p.px) * damping
        const vy = (p.y - p.py) * damping
        highest = Math.max(highest, Math.abs(vx) + Math.abs(vy))
        p.px = p.x
        p.py = p.y
        p.x += clamp(vx, TOP_SPEED)
        p.y += clamp(vy, TOP_SPEED) + GRAVITY
      }
    }
    return highest
  }

  #pull() {
    const body = this.#dragged && this.#find(this.#dragged.key)
    if (!body || !this.#dragged) return
    const middle = shape(body.points)
    const dx = clamp((this.#dragged.x - middle.x) * 0.12, DRAG_SPEED)
    const dy = clamp((this.#dragged.y - middle.y) * 0.12, DRAG_SPEED)
    // replace the velocity, adding to it would keep accelerating
    const count = body.points.length
    const vx = body.points.reduce((sum, p) => sum + p.x - p.px, 0) / count
    const vy = body.points.reduce((sum, p) => sum + p.y - p.py, 0) / count
    for (const p of body.points) {
      p.x += dx
      p.y += dy
      p.px += dx + vx
      p.py += dy + vy
    }
  }

  #keepShape({ points, nowArea, nowSlack }: Moving) {
    const count = points.length
    const skin = 2 * Math.sqrt(Math.PI * nowArea) * nowSlack
    const edge = skin / count
    for (let i = 0; i < count; i++) hold(points[i], points[(i + 1) % count], edge, 0.45, 0.14)
    // keep every second point apart so the skin doesn't fold
    for (let i = 0; i < count; i++) hold(points[i], points[(i + 2) % count], edge * 1.5, 0, 0.25)

    const push = clamp((nowArea - shape(points).area) / skin, 5)
    const first = { x: points[0].x, y: points[0].y }
    let before = { x: points[count - 1].x, y: points[count - 1].y }
    for (let i = 0; i < count; i++) {
      const p = points[i]
      const after = i + 1 < count ? points[i + 1] : first
      const dx = after.x - before.x
      const dy = after.y - before.y
      const across = length(dx, dy) || 1
      before = { x: p.x, y: p.y }
      p.x += (dy / across) * push
      p.y -= (dx / across) * push
    }
  }

  // pushes other bodies' points out, and our nearest edge back
  #pushOut(body: Moving) {
    const { points } = body
    const { left, right, top, bottom } = box(points)
    for (const other of this.#bodies) {
      if (other === body) continue
      const its = other.box
      if (its.left > right || its.right < left || its.top > bottom || its.bottom < top) continue
      for (const p of other.points) {
        if (p.x < left || p.x > right || p.y < top || p.y > bottom || !contains(points, p.x, p.y)) continue
        let nearest = Infinity
        let q = points[0]
        let r = q
        let along = 0
        let mx = 0
        let my = 0
        for (let i = 0; i < points.length; i++) {
          const a = points[i]
          const b = points[(i + 1) % points.length]
          const dx = b.x - a.x
          const dy = b.y - a.y
          const t = Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy || 1)))
          const ex = a.x + dx * t - p.x
          const ey = a.y + dy * t - p.y
          const distance = ex * ex + ey * ey
          if (distance >= nearest) continue
          nearest = distance
          q = a
          r = b
          along = t
          mx = ex
          my = ey
        }
        p.x += mx * 0.5
        p.y += my * 0.5
        q.x -= mx * 0.5 * (1 - along)
        q.y -= my * 0.5 * (1 - along)
        r.x -= mx * 0.5 * along
        r.y -= my * 0.5 * along
      }
    }
  }

  #keepInside({ points }: Moving) {
    const { width, height, floor } = this
    for (const p of points) {
      p.x = Math.max(EDGE, Math.min(width - EDGE, p.x))
      p.y = Math.max(EDGE, p.y)
      if (p.y > floor - 2) {
        p.y = floor - 2
        p.px += (p.x - p.px) * 0.25 // floor friction
      }
      const cx = Math.max(CORNER, Math.min(width - CORNER, p.x))
      const cy = Math.max(CORNER, Math.min(height - CORNER, p.y))
      const distance = length(p.x - cx, p.y - cy)
      if (distance > CORNER - EDGE) {
        p.x = cx + ((p.x - cx) * (CORNER - EDGE)) / distance
        p.y = cy + ((p.y - cy) * (CORNER - EDGE)) / distance
      }
    }
  }
}
