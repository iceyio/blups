import type { Face, ProjectNow, Snapshot } from '../api'
import { bytes } from '../format'
import { type Mood, stretch } from './life'
import { MIN_AREA, pack } from './pack'
import { type Body, box, type JarSim, type Jelly, type Point, shape } from './physics'

// key of the "little ones" jelly, no project can have it
export const LITTLE = '\0little'

// size for stopped projects
const OUTLINE_AREA = 8000
// share of the jar when there are no memory numbers
const UNKNOWN_SIZE = 0.06
// max share of the jar for outlines
const MOST_OUTLINES = 0.15
// fits "12 little ones"
const LITTLE_AREA = 14000
const SLACK: Record<Face, number> = { happy: 1.05, stuffed: 1.05, sleepy: 1.17, fellOver: 1.3 }

export type Look = {
  name: string
  facts: string[]
  face: Face | null
  color: number | null
  outline: boolean
  // per container, for the light spots
  parts: number[]
  keys: string[]
}

export type Scene = { jellies: Jelly[]; looks: Map<string, Look>; floor: number; pxPerByte: number }

function look(project: ProjectNow, memKnown: boolean): Look {
  const { speed, presence, containers } = project
  const outline = presence !== 'running'
  const facts = outline ? (presence === 'stopped' ? ['stopped'] : []) : memKnown ? [bytes(project.mem)] : []
  if (!outline && speed.state === 'slow') facts.push(`slow, ${speed.ms} ms`)
  if (!outline && speed.state === 'down') facts.push('not responding')
  return {
    name: project.name,
    facts,
    face: presence === 'stopped' ? null : project.face,
    color: project.color,
    outline,
    parts: containers.map((container) => container.mem).filter((mem) => mem > 0),
    keys: [project.key],
  }
}

// full height = total ram
export function arrange({ host, projects, systemMem, memKnown }: Snapshot, width: number, height: number): Scene {
  const total = Math.max(host.memTotal, 1)
  const pxPerByte = (width * height) / total
  const used = projects.reduce((sum, project) => sum + project.mem, 0) * pxPerByte
  const running = projects.filter((project) => project.presence === 'running')
  const slots = running.map(({ key, mem, problems }) => ({ key, mem, trouble: problems.length > 0 }))
  const { little } = memKnown ? pack(slots, pxPerByte, used) : { little: [] as string[] }
  const unknownArea = width * height * Math.min(UNKNOWN_SIZE, 0.6 / Math.max(1, running.length))
  const share = (width * height * MOST_OUTLINES) / Math.max(1, projects.length - running.length)
  const outlineArea = Math.max(MIN_AREA, Math.min(OUTLINE_AREA, share))

  const jellies: Jelly[] = []
  const looks = new Map<string, Look>()
  for (const project of projects) {
    if (little.includes(project.key)) continue
    const outline = project.presence !== 'running'
    const area = outline ? outlineArea : memKnown ? Math.max(MIN_AREA, project.mem * pxPerByte) : unknownArea
    jellies.push({ key: project.key, area, slack: project.presence === 'stopped' ? SLACK.happy : SLACK[project.face] })
    looks.set(project.key, look(project, memKnown))
  }
  if (little.length) {
    const mem = projects.reduce((sum, { key, mem }) => sum + (little.includes(key) ? mem : 0), 0)
    jellies.push({ key: LITTLE, area: Math.max(LITTLE_AREA, mem * pxPerByte), slack: SLACK.happy })
    const name = `${little.length} little ones`
    looks.set(LITTLE, { name, facts: [bytes(mem)], face: 'happy', color: null, outline: false, parts: [], keys: little })
  }
  return { jellies, looks, floor: height - Math.min(1, systemMem / total) * height, pxPerByte }
}

// 3 to 7 marks above 2 gb
export function marks(total: number): number[] {
  // too close to the lid
  const below = (step: number) => Math.ceil((total * 0.97) / step) - 1
  let step = 0.5e9
  while (below(step * 2) >= 3) step *= 2
  return Array.from({ length: Math.max(0, below(step)) }, (_, n) => (n + 1) * step)
}

export function fit(text: string, width: number, measure: (text: string) => number): string {
  if (measure(text) <= width) return text
  const letters = [...text]
  let [fits, tooLong] = [0, letters.length]
  while (tooLong - fits > 1) {
    const middle = (fits + tooLong) >> 1
    if (measure(letters.slice(0, middle).join('') + '…') <= width) fits = middle
    else tooLong = middle
  }
  return letters.slice(0, fits).join('') + '…'
}

const COLORS = ['ink', 'soft', 'on-jelly', 'sand', 'little', 'shine', 'jelly-0', 'jelly-1', 'jelly-2', 'jelly-3', 'jelly-4'] as const
export type Theme = Record<(typeof COLORS)[number], string> & { font: string }

// canvas can't read css variables
export function readTheme(element: Element): Theme {
  const style = getComputedStyle(element)
  const theme = Object.fromEntries(COLORS.map((name) => [name, style.getPropertyValue(`--color-${name}`).trim()]))
  return { ...theme, font: style.getPropertyValue('--font-sans') || 'sans-serif' } as Theme
}

// 60x32 grid
export const FACES = {
  smile: 'M23 18q7 8 14 0',
  sleepy: 'M7 10q6 6 12 0M41 10q6 6 12 0',
  shut: 'M8.4 11.5h9.2M42.4 11.5h9.2',
  stuffed: 'M8 5l9 6-9 6M52 5l-9 6 9 6M22 24q4-4 8 0t8 0',
  fellOver: 'M8 6l9 9M17 6l-9 9M43 6l9 9M52 6l-9 9M24 25h12',
}
const paths = new Map<string, Path2D>()
function pathOf(name: keyof typeof FACES): Path2D {
  let path = paths.get(name)
  if (!path) paths.set(name, (path = new Path2D(FACES[name])))
  return path
}

function drawFace(g: CanvasRenderingContext2D, face: Face, x: number, y: number, width: number, { open, look }: Mood) {
  const eye = (cx: number, cy: number, rx: number, ry: number) => {
    g.beginPath()
    g.ellipse(cx, cy, rx, ry, 0, 0, Math.PI * 2)
    g.fill()
  }
  g.save()
  g.translate(x - width / 2, y - width * 0.26)
  g.scale(width / 60, width / 60)
  g.strokeStyle = g.fillStyle
  g.lineWidth = 3.6
  g.lineCap = g.lineJoin = 'round'
  // the eyes move more than the face
  g.translate(look * 1.5, 0)
  const eyes = (ry: number) => [13, 47].forEach((cx) => eye(cx + look * 2.5, 11, 4.6, ry))
  if (face === 'happy') {
    if (open) eyes(4.6)
    else g.stroke(pathOf('shut'))
    g.stroke(pathOf('smile'))
  } else if (face === 'sleepy') {
    if (open) eyes(2.6)
    else g.stroke(pathOf('sleepy'))
    eye(30, 22, 3.4, 4.4)
  } else g.stroke(pathOf(face))
  g.restore()
}

// smooth curve through the edge midpoints
function outline(g: CanvasRenderingContext2D, points: readonly Point[]) {
  g.beginPath()
  for (let i = 0; i <= points.length; i++) {
    const p = points[i % points.length]
    const q = points[(i + 1) % points.length]
    if (i === 0) g.moveTo((p.x + q.x) / 2, (p.y + q.y) / 2)
    else g.quadraticCurveTo(p.x, p.y, (p.x + q.x) / 2, (p.y + q.y) / 2)
  }
}

function drawBody(g: CanvasRenderingContext2D, { points }: Body, look: Look, pxPerByte: number, theme: Theme, chosen: boolean) {
  const { x, y, area } = shape(points)
  const size = Math.sqrt(Math.max(area, 1))
  g.save()
  outline(g, points)
  if (look.outline) {
    g.setLineDash([7, 7])
    g.lineWidth = chosen ? 5 : 3
    g.strokeStyle = theme.soft
    g.stroke()
    g.restore()
    return
  }
  g.fillStyle = look.color === null ? theme.little : theme[`jelly-${look.color % 5}` as keyof Theme]
  g.fill()
  if (chosen) {
    g.lineWidth = 4
    g.strokeStyle = theme.ink
    g.stroke()
  }
  g.clip()
  if (look.parts.length > 1) {
    g.fillStyle = theme.shine
    g.globalAlpha = 0.22
    look.parts.forEach((mem, n) => {
      const angle = (n / look.parts.length) * Math.PI * 2 + 0.9
      g.beginPath()
      g.arc(x + Math.cos(angle) * size * 0.3, y + Math.sin(angle) * size * 0.3, Math.sqrt((mem * pxPerByte) / Math.PI) * 0.5, 0, Math.PI * 2)
      g.fill()
    })
  }
  g.beginPath()
  points.forEach((p, i) => {
    const part = i / points.length
    if (part > 0.54 && part < 0.7) g.lineTo(x + (p.x - x) * 0.84, y + (p.y - y) * 0.84)
  })
  g.globalAlpha = 0.62
  g.lineWidth = Math.max(4, size * 0.045)
  g.lineCap = g.lineJoin = 'round'
  g.strokeStyle = theme.shine
  g.stroke()
  g.restore()
}

function drawLabel(g: CanvasRenderingContext2D, { points }: Body, look: Look, theme: Theme, mood: Mood) {
  const { x, y, area } = shape(points)
  const { left, right, top, bottom } = box(points)
  const size = Math.sqrt(Math.max(area, 1))
  const face = Math.max(26, size * 0.4)
  const big = Math.max(size < 60 ? 12 : 14, Math.min(25, size * 0.105))
  const small = Math.max(12, big * 0.78)
  g.fillStyle = look.outline ? theme.ink : theme['on-jelly']

  // centered. drops what doesn't fit, the name last
  const room = bottom - top - 12
  const nameHeight = big * 1.15
  const faceHeight = look.face && face * 0.42 + nameHeight <= room ? face * 0.42 : 0
  const gap = faceHeight ? Math.max(3, size * 0.09 - 6) : 0
  const factHeight = small * 1.2
  const facts = look.facts.slice(0, Math.max(0, Math.floor((room - faceHeight - gap - nameHeight) / factHeight)))
  const height = faceHeight + gap + nameHeight + facts.length * factHeight
  let at = Math.max(top + 6, Math.min(bottom - 6 - height, y - height / 2))

  if (look.face && faceHeight) drawFace(g, look.face, x, at + faceHeight / 2, face, mood)
  if (look.face === 'sleepy' && size > 90) {
    for (const [px, across, up] of [[22, 0.75, 0.3], [16, 0.95, 0.38]]) {
      g.font = `600 ${px}px ${theme.font}`
      g.fillText('z', x + face * across, y - size * up)
    }
  }
  at += faceHeight + gap
  const write = (words: string, weight: number, px: number, lineHeight: number) => {
    g.font = `${weight} ${px}px ${theme.font}`
    g.fillText(fit(words, (right - left) * 0.84, (t) => g.measureText(t).width), x, at + lineHeight * 0.8)
    at += lineHeight
  }
  write(look.name, 600, big, nameHeight)
  for (const fact of facts) write(fact, 500, small, factHeight)
}

// is there room for the "free" text. keeps `was` while moving, so it doesn't flicker
export function roomy(sim: Pick<JarSim, 'settled' | 'bodies'>, { memTotal, memAvailable }: Snapshot['host'], was: boolean | null): boolean {
  if (memAvailable <= memTotal * 0.175) return false
  if (was !== null && !sim.settled) return was
  return Math.min(...sim.bodies.map(({ points }) => box(points).top)) > (was ? 86 : 96)
}

// the idle wobble and its frame
export type Wobble = { key: string; frame: number }
export type Shown = {
  scene: Scene
  snapshot: Snapshot
  selected: string | null
  moods: Map<string, Mood>
  wobble: Wobble | null
  room: boolean
}

export function draw(g: CanvasRenderingContext2D, sim: JarSim, theme: Theme, { scene, snapshot, selected, moods, wobble, room }: Shown) {
  const { width, height, floor } = sim
  g.clearRect(0, 0, width, height)
  g.textAlign = 'center'
  g.fillStyle = theme.sand
  g.fillRect(0, floor, width, height - floor)
  g.fillStyle = theme.ink
  if (height - floor > 20) {
    g.font = `500 14px ${theme.font}`
    g.fillText(`system, ${bytes(snapshot.systemMem)}`, width / 2, floor + (height - floor) / 2 + 5)
  }
  if (room) {
    g.font = `600 34px ${theme.font}`
    g.fillText(bytes(snapshot.host.memAvailable), width / 2, 62)
    g.font = `500 16px ${theme.font}`
    g.fillText('free', width / 2, 84)
  }
  // only drawn, moving the real body would push the others around
  const each = (drawOne: (body: Body, look: Look) => void) => {
    for (const body of sim.bodies) {
      const look = scene.looks.get(body.key)
      if (!look) continue
      g.save()
      if (wobble?.key === body.key) {
        const { left, right, top, bottom } = box(body.points)
        const tall = stretch(wobble.frame, bottom - top)
        g.translate((left + right) / 2, bottom)
        g.scale(1 / tall, tall)
        g.translate(-(left + right) / 2, -bottom)
      }
      drawOne(body, look)
      g.restore()
    }
  }
  each((body, look) => drawBody(g, body, look, scene.pxPerByte, theme, selected !== null && look.keys.includes(selected)))
  each((body, look) => drawLabel(g, body, look, theme, moods.get(body.key)!))
}
