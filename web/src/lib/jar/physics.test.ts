import { expect, test } from 'vitest'
import { MIN_AREA } from './pack'
import { box, CORNER, JarSim, type Jelly, type Point, shape, tangled } from './physics'

// 4 gb jar at 1360x860, 340 mb system
const [W, H] = [586, 750]
const FLOOR = H - (340 / 4000) * H
const PER_MB = (W * H) / 4000
const jelly = (key: string, mb: number, slack = 1.05): Jelly => ({ key, area: Math.max(MIN_AREA, mb * PER_MB), slack })
const five = () => [jelly('gitea', 540), jelly('jellyfin', 520), jelly('discourse', 240), jelly('discord-bot', 130), jelly('vaultwarden', 70)]
const forty = () => Array.from({ length: 40 }, (_, n) => jelly(`app-${n}`, 20 + ((n * n) / 1600) * 110))

const run = (sim: JarSim) => {
  let steps = 0
  while (sim.step()) steps++
  return steps
}
const filled = (jellies: Jelly[]) => {
  const sim = new JarSim(W, H, FLOOR)
  sim.set(jellies)
  return sim
}

function expectInside(sim: JarSim, width = W, height = H, floor = FLOOR) {
  for (const body of sim.bodies) {
    for (const { x, y } of body.points) {
      const inside = x >= 0 && x <= width && y >= 0 && y <= floor
      const cx = Math.min(Math.max(x, CORNER), width - CORNER)
      const cy = Math.min(Math.max(y, CORNER), height - CORNER)
      expect(inside && Math.hypot(x - cx, y - cy) <= CORNER, `${body.key} at ${x}, ${y}`).toBe(true)
    }
  }
}

function expectAreas(sim: JarSim) {
  for (const body of sim.bodies) {
    expect(Math.abs(shape(body.points).area / body.area - 1), body.key).toBeLessThan(0.08)
  }
}

// visible part of the jellies
function seenPart(sim: JarSim) {
  const covered = sim.bodies.reduce((sum, body) => sum + shape(body.points).area, 0)
  let seen = 0
  for (let x = 0; x < sim.width; x += 4) for (let y = 0; y < sim.height; y += 4) if (sim.at(x, y)) seen += 16
  return seen / covered
}

test.each([
  ['the five of the mockup', five()],
  ['forty', forty()],
  ['an almost full jar', [jelly('gitea', 2200), jelly('jellyfin', 640, 1.17), jelly('discourse', 240), jelly('discord-bot', 130), jelly('vaultwarden', 70)]],
])('settles and areas hold: %s', (_, jellies) => {
  const sim = filled(jellies)
  expect(run(sim)).toBeLessThanOrEqual(420)
  expect(sim.step(), 'it stays settled').toBe(false)
  expectAreas(sim)
  expectInside(sim)
})

test('jellies do not overlap', () => {
  const sim = filled(five())
  run(sim)
  for (const body of sim.bodies) {
    const middle = shape(body.points)
    expect(sim.at(middle.x, middle.y)).toBe(body.key)
  }
  // side by side, not overlapping
  expect(seenPart(sim)).toBeGreaterThan(0.96)
  expect(sim.at(W / 2, 5)).toBeNull()
})

// 40 are slow on a busy machine
test.each([['five', five()], ['forty', forty()]])('stays in, whatever happens to it: %s', { timeout: 30_000 }, (_, jellies) => {
  let seed = 7
  const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647
  const sim = filled(jellies)
  for (let n = 0; n < 200; n++) {
    const { key } = jellies[Math.floor(random() * jellies.length)]
    const [x, y] = [random() * W * 1.4 - W * 0.2, random() * H * 1.4 - H * 0.2]
    if (random() < 0.5) sim.poke(key, x, y)
    else sim.drag(key, x, y)
    for (let step = 0; step < 4; step++) sim.step()
    if (random() < 0.5) sim.drop()
  }
  expectInside(sim)
  sim.drop()
  run(sim)
  expectInside(sim)
  expectAreas(sim)
})

test('grows without starting over', () => {
  const sim = filled(five())
  run(sim)
  const before = [...sim.bodies]
  sim.set([jelly('gitea', 1400, 1.17), ...five().slice(1)])
  expect(sim.step()).toBe(true)
  run(sim)
  expect(sim.bodies.length).toBe(5)
  sim.bodies.forEach((body, n) => expect(body).toBe(before[n]))
  expectAreas(sim)
})

test('new ones drop in from the top, removed ones leave', () => {
  const sim = filled(five())
  run(sim)
  sim.set([...five().slice(1), jelly('new', 300)])
  expect(sim.bodies.map((body) => body.key)).toEqual(['jellyfin', 'discourse', 'discord-bot', 'vaultwarden', 'new'])
  expect(shape(sim.bodies[4].points).y).toBeLessThan(H / 4)
  run(sim)
  expect(shape(sim.bodies[4].points).y).toBeGreaterThan(H / 4)
  expectAreas(sim)
  expectInside(sim)
})

test('small changes do not wake it, a slow drift does', () => {
  const sim = filled(five())
  run(sim)
  sim.set(five().map((j) => ({ ...j, area: j.area * 1.02 })))
  sim.resize(W, H, FLOOR - 2)
  expect(sim.step()).toBe(false)
  sim.set(five().map((j) => ({ ...j, area: j.area * 1.04 })))
  expect(sim.step()).toBe(true)
})

test('a new size of the page', () => {
  const sim = filled(five())
  run(sim)
  const [width, height, floor] = [340, 430, 393]
  sim.resize(width, height, floor)
  sim.set(five().map((j) => ({ ...j, area: (j.area / (W * H)) * width * height })))
  run(sim)
  expectInside(sim, width, height, floor)
  expectAreas(sim)
})

test('settle does it all at once', () => {
  const sim = filled(forty())
  sim.settle()
  for (const { key, points } of sim.bodies) {
    const { left, right, top, bottom } = box(points)
    expect(Math.min(right - left, bottom - top), `${key} can be tapped`).toBeGreaterThanOrEqual(44)
  }
  expect(sim.step()).toBe(false)
  expectAreas(sim)
})

test('a much smaller jar does not push them into each other', () => {
  const sim = filled(forty())
  run(sim)
  const [width, height, floor] = [288, 420, 385]
  const smaller = forty().slice(16).map((one) => ({ ...one, area: Math.max(MIN_AREA, one.area * 0.26) }))
  sim.resize(width, height, floor)
  sim.set([...smaller, { key: 'little', area: 9000, slack: 1.05 }])
  run(sim)
  expectInside(sim, width, height, floor)
  expect(seenPart(sim)).toBeGreaterThan(0.95)
})

// self-crossing or stuck inside another
const broken = (sim: JarSim) =>
  sim.bodies.filter(({ key, points }) => {
    const { x, y } = shape(points)
    return tangled(points) || sim.at(x, y) !== key
  }).map(({ key }) => key)

test('what is tangled', () => {
  const ring = (...all: [number, number][]): Point[] => all.map(([x, y]) => ({ x, y, px: x, py: y }))
  expect(tangled(ring([0, 0], [10, 0], [10, 10], [0, 10]))).toBe(false)
  expect(tangled(ring([0, 0], [10, 10], [10, 0], [0, 10]))).toBe(true)
})

test('dragging one through the others leaves nothing tangled or stuck', () => {
  const spots = [[0.9, 0.9], [0.1, 0.9], [0.5, 0.1], [0.95, 0.5], [0.05, 0.95]]
  for (const { key } of five()) {
    const sim = filled(five())
    run(sim)
    for (const [x, y] of spots) {
      sim.drag(key, x * W, y * H)
      for (let n = 0; n < 15; n++) sim.step()
    }
    sim.drop()
    run(sim)
    expect([key, broken(sim)]).toEqual([key, []])
    expectInside(sim)
  }
})

test('a dragged jelly still follows the pointer', () => {
  const sim = filled([jelly('discord-bot', 130)])
  run(sim)
  sim.drag('discord-bot', 480, 150)
  for (let n = 0; n < 60; n++) sim.step()
  const { x, y } = shape(sim.bodies[0].points)
  expect(Math.hypot(x - 480, y - 150)).toBeLessThan(25)
})

test('a tangled jelly gets loose by itself', () => {
  const sim = filled(five())
  run(sim)
  const { points } = sim.bodies.find(({ key }) => key === 'jellyfin')!
  // swap every second point with the opposite one
  const half = Math.floor(points.length / 2)
  for (let i = 0; i < half; i += 2) {
    const [p, q] = [points[i], points[i + half]]
    ;[p.x, p.y, p.px, p.py, q.x, q.y, q.px, q.py] = [q.x, q.y, q.x, q.y, p.x, p.y, p.x, p.y]
  }
  expect(broken(sim)).toContain('jellyfin')
  sim.poke('discord-bot', 0, 0)
  expect(run(sim)).toBeLessThan(2000)
  expect(broken(sim)).toEqual([])
  expectAreas(sim)
})

test('tight floor still places every jelly with non-zero area', () => {
  const sim = new JarSim(340, 424, 45)
  sim.set([jelly('gitea', 300), jelly('discourse', 200)])
  run(sim)
  expect(sim.bodies.length).toBe(2)
  for (const body of sim.bodies) {
    expect(shape(body.points).area, body.key).toBeGreaterThan(100)
    for (const { x, y } of body.points) {
      expect(x >= 0 && x <= 340 && y >= 0 && y <= 45, `${body.key} at ${x}, ${y}`).toBe(true)
    }
  }
})
