import { cleanup, render } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import { box, JarSim } from '../lib/jar/physics'
import { project, snapshot, stubCanvas } from '../lib/testing'
import Jar from './Jar.svelte'

const gitea = project('gitea', 1.4e9, { face: 'sleepy', speed: { state: 'slow', ms: 810, usual: 90, url: 'http://a/', guessed: false, guess: null } })
const jar = (projects = [gitea, project('discourse', 2.4e8)], more = {}) => {
  const props = { snapshot: snapshot(projects, more), selected: null as string | null, onboop: vi.fn(), onlittle: vi.fn() }
  const { container, rerender } = render(Jar, props)
  const canvas = container.querySelector('canvas')!
  const pointer = (type: string, x: number, y: number) =>
    canvas.dispatchEvent(new PointerEvent(`pointer${type}`, { clientX: x, clientY: y, bubbles: true, pointerId: 1 }))
  return { props, container, canvas, pointer, rerender }
}

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

test('what it says', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  const { container } = jar()
  expect(drawn.texts()).toEqual(expect.arrayContaining(['system, 340 MB', '2 GB', 'free', 'gitea', '1.4 GB', 'slow, 810 ms', 'z', 'discourse', '240 MB']))
  expect([...container.querySelectorAll('[data-mark]')].map((mark) => mark.textContent)).toEqual(['1 GB', '2 GB', '3 GB'])
})

test('the canvas is hidden from screen readers', () => {
  stubCanvas({ reducedMotion: true })
  expect(jar().canvas.getAttribute('aria-hidden')).toBe('true')
})

test('boop or drag', () => {
  const drawn = stubCanvas({ reducedMotion: false })
  const { pointer, props } = jar()
  drawn.run()
  const { x, y } = drawn.find('gitea')
  pointer('down', x, y)
  expect(props.onboop.mock.calls, 'at the press, not once it is let go').toEqual([['gitea']])
  pointer('move', x + 7, y)
  pointer('up', x + 7, y)
  expect(props.onboop).toHaveBeenCalledTimes(1)
  drawn.run()

  const again = drawn.find('gitea')
  pointer('down', again.x, again.y)
  pointer('move', again.x + 8, again.y)
  pointer('move', again.x, again.y)
  pointer('up', again.x, again.y)
  expect(props.onboop, 'a drag chooses it as well').toHaveBeenCalledTimes(2)
  expect(drawn.run(), 'it comes to rest after being let go').toBeGreaterThan(10)

  // the browser took over to scroll
  const last = drawn.find('gitea')
  pointer('down', last.x, last.y)
  pointer('cancel', last.x, last.y)
  pointer('down', 293, 4)
  pointer('up', 293, 4)
  expect(props.onboop).toHaveBeenCalledTimes(3)
})

test('on a narrow page, a jelly is chosen once it is let go', () => {
  const drawn = stubCanvas({ reducedMotion: false })
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: query.includes('max-width') }))
  const { pointer, props } = jar()
  drawn.run()
  const { x, y } = drawn.find('gitea')
  pointer('down', x, y)
  pointer('move', x + 20, y)
  expect(props.onboop).not.toHaveBeenCalled()
  pointer('up', x + 20, y)
  pointer('down', x, y)
  pointer('cancel', x, y)
  expect(props.onboop, 'not when the browser took over to scroll').toHaveBeenCalledTimes(1)
})

test('little ones', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  const { pointer, props } = jar([project('gitea', 2e8), ...Array.from({ length: 12 }, (_, n) => project(`tiny-${n}`, 1e6))])
  const { x, y } = drawn.find('12 little ones')
  pointer('down', x, y)
  pointer('up', x, y)
  expect([props.onlittle.mock.calls.length, props.onboop.mock.calls.length]).toEqual([1, 0])
})

test('long names fit', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  jar([project('n'.repeat(80), 2.4e8)])
  const name = drawn.texts().find((text) => text.startsWith('nnn'))!
  expect(name.endsWith('…')).toBe(true)
  expect(name.length).toBeLessThan(30)
})

test('stopped and fallen projects are outlines with a name', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  jar([project('off', 0, { presence: 'stopped' }), project('discord-bot', 0, { presence: 'fallen', face: 'fellOver' })])
  expect(drawn.texts()).toEqual(expect.arrayContaining(['off', 'stopped', 'discord-bot']))
  expect(drawn.texts()).not.toContain('0 MB')
})

test('reduced motion', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  const settle = vi.spyOn(JarSim.prototype, 'settle')
  vi.useFakeTimers({ toFake: ['setInterval', 'setTimeout'] })
  const { pointer } = jar()
  expect(settle).toHaveBeenCalled()
  const { x, y } = drawn.find('gitea')
  pointer('down', x, y)
  pointer('move', x + 50, y)
  pointer('up', x + 50, y)
  vi.advanceTimersByTime(20_000)
  expect(drawn.waiting()).toBe(0)
})

test('a settled jar is quiet', async () => {
  const drawn = stubCanvas({ reducedMotion: false })
  vi.useFakeTimers({ toFake: ['setInterval', 'setTimeout'] })
  const step = vi.spyOn(JarSim.prototype, 'step')
  const { rerender, props } = jar()
  expect(drawn.run()).toBeLessThanOrEqual(421)
  step.mockClear()
  vi.advanceTimersByTime(20_000)
  expect([drawn.waiting(), step.mock.calls.length], 'one wobble at a time, and only when frames come').toEqual([1, 0])
  const before = drawn.find('gitea')
  expect(drawn.run(), 'a wobble is short').toBeLessThan(60)
  expect(drawn.find('gitea'), 'and moves nothing').toEqual(before)
  vi.advanceTimersByTime(3000)
  expect(drawn.waiting(), 'with a rest after it').toBe(0)

  // redraws without starting the loop
  await rerender({ ...props, snapshot: snapshot([{ ...gitea, mem: 1.41e9 }, project('discourse', 2.41e8)]) })
  expect([drawn.waiting(), drawn.texts().includes('241 MB')]).toEqual([0, true])
  await rerender({ ...props, snapshot: snapshot([gitea, project('discourse', 6e8)]) })
  expect(drawn.waiting()).toBe(1)
})

test('choosing a row boops its jelly', async () => {
  const drawn = stubCanvas({ reducedMotion: false })
  const poke = vi.spyOn(JarSim.prototype, 'poke')
  const { rerender, props } = jar()
  drawn.run()
  await rerender({ ...props, selected: 'discourse' })
  expect(poke.mock.calls.map(([key]) => key)).toEqual(['discourse'])
  await rerender({ ...props, snapshot: snapshot([gitea, project('discourse', 2.4e8)]), selected: 'discourse' })
  expect(poke, 'not again with every new number').toHaveBeenCalledTimes(1)
})

test('text stays on its jelly, also in a crowd', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  const boxes = vi.spyOn(JarSim.prototype, 'bodies', 'get')
  const crowd = Array.from({ length: 40 }, (_, n) => project(`${n}`, (8 + (n * n) / 8) * 1e6, { mem: (8 + (n * n) / 8) * 1e6 + n }))
  jar([...crowd, project('discord-bot', 0, { presence: 'fallen', face: 'fellOver' })])
  const bodies = boxes.mock.results.at(-1)!.value as JarSim['bodies']
  expect(bodies.length).toBe(41)
  for (const { key, points } of bodies) {
    const { left, right, top, bottom } = box(points)
    const lines = drawn.all().filter(({ text, x, y }) => x > left && x < right && y > top && y < bottom + 9 && text !== 'free')
    const own = lines.filter(({ text }) => text === key)
    expect(own.length, `${key} has its name`).toBe(1)
    // facts sit right below the name
    for (const { text, x, y } of lines.filter((line) => line.x === own[0].x)) {
      expect(y < bottom - 4 && y > top + 12, `${text} of ${key} at ${x}, ${y}, from ${top} to ${bottom}`).toBe(true)
    }
  }
})

test('an empty jar can be drawn', () => {
  const drawn = stubCanvas({ reducedMotion: true })
  jar([])
  expect(drawn.texts()).toEqual(['system, 340 MB', '2 GB', 'free'])
})

test('leaving stops everything', () => {
  const drawn = stubCanvas({ reducedMotion: false })
  jar()
  cleanup()
  expect(drawn.waiting()).toBe(0)
})
