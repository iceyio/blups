<script lang="ts">
  import { untrack } from 'svelte'
  import type { Snapshot } from '../lib/api'
  import { bytes } from '../lib/format'
  import { arrange, draw, LITTLE, marks, readTheme, roomy, type Scene, type Wobble } from '../lib/jar/draw'
  import { BEAT, mood, WOBBLE } from '../lib/jar/life'
  import { JarSim, shape } from '../lib/jar/physics'
  import { theme } from '../lib/theme.svelte'

  type Props = {
    snapshot: Snapshot
    selected: string | null
    onboop: (key: string) => void
    onlittle: (keys: string[]) => void
  }
  let { snapshot, selected, onboop, onlittle }: Props = $props()

  // beats between wobbles
  const rest = () => 25 + Math.random() * 30
  // px before it counts as a drag
  const DRAG_FROM = 7

  let tank: HTMLDivElement
  let canvas: HTMLCanvasElement
  let sim: JarSim | undefined
  let scene: Scene
  let paint = () => {}
  let frame = 0
  let beat = 0
  let wobble: Wobble | null = null
  let nextWobble = rest()
  let shown = ''
  let held: { key: string; x: number; y: number; dragging: boolean; chosen: boolean } | null = null
  // last one that wobbled from being selected
  let booped: string | null = null

  const stillness = matchMedia('(prefers-reduced-motion: reduce)')

  // keeps drawing while something moves
  function show() {
    if (!sim || frame) return
    if (stillness.matches) sim.settle()
    if (sim.settled && !wobble) paint()
    else frame = requestAnimationFrame(tick)
  }

  function tick() {
    frame = 0
    const moving = sim!.step()
    if (wobble && ++wobble.frame > WOBBLE) wobble = null
    paint()
    if (moving || wobble) frame = requestAnimationFrame(tick)
  }

  function fill() {
    const [width, height] = [tank.clientWidth, tank.clientHeight]
    if (!width || !height) return
    scene = arrange(snapshot, width, height)
    sim ??= new JarSim(width, height, scene.floor)
    sim.resize(width, height, scene.floor)
    sim.set(scene.jellies)
    show()
  }

  const moods = () =>
    new Map([...scene.looks].map(([key, { face }]) => [key, mood(face, key, stillness.matches ? null : beat)]))

  function live() {
    if (!sim || stillness.matches || document.hidden) return
    beat++
    if (!sim.settled || wobble) {
      nextWobble = beat + rest()
      return // the loop draws it
    }
    const able = [...scene.looks].filter(([, { face, outline }]) => face && face !== 'fellOver' && !outline)
    if (beat < nextWobble || !able.length) {
      if (JSON.stringify([...moods()]) !== shown) paint()
      return
    }
    wobble = { key: able[Math.floor(Math.random() * able.length)][0], frame: 0 }
    show()
  }

  $effect(() => {
    const g = canvas.getContext('2d')
    if (!g) return
    let colors = readTheme(canvas)
    let room: boolean | null = null
    paint = () => {
      room = roomy(sim!, snapshot.host, room)
      const now = moods()
      shown = JSON.stringify([...now])
      draw(g, sim!, colors, { scene, snapshot, selected, moods: now, wobble, room })
    }

    $effect(() => {
      void theme.name
      colors = readTheme(canvas)
      if (sim) paint()
    })

    const sizes = new ResizeObserver(() => {
      const sharpness = Math.min(2, devicePixelRatio || 1)
      canvas.width = tank.clientWidth * sharpness
      canvas.height = tank.clientHeight * sharpness
      g.setTransform(sharpness, 0, 0, sharpness, 0, 0)
      fill()
    })
    untrack(() => sizes.observe(tank))

    // canvas doesn't wait for fonts
    document.fonts?.load(`600 16px ${colors.font}`).then(show, () => {})

    const living = setInterval(live, BEAT)

    return () => {
      sizes.disconnect()
      clearInterval(living)
      cancelAnimationFrame(frame)
      frame = 0
      wobble = null
      sim = undefined
    }
  })

  $effect(() => {
    void snapshot
    if (sim) untrack(fill)
  })

  $effect(() => {
    const key = selected
    untrack(() => {
      const body = key !== booped && sim?.bodies.find((body) => body.key === key)
      if (body) {
        const middle = shape(body.points)
        sim!.poke(body.key, middle.x, middle.y + 10)
      }
      booped = key
      show()
    })
  })

  const spot = (event: PointerEvent) => {
    const { left, top } = canvas.getBoundingClientRect()
    return { x: event.clientX - left, y: event.clientY - top }
  }

  function choose(key: string) {
    booped = key
    onboop(key)
  }

  function press(event: PointerEvent) {
    const { x, y } = spot(event)
    const key = sim?.at(x, y)
    if (!key) return
    // not a click on the background
    event.preventDefault()
    canvas.setPointerCapture(event.pointerId)
    // on small screens selecting scrolls to the panel, so wait for the release
    const chosen = key !== LITTLE && !matchMedia('(max-width: 859.98px)').matches
    held = { key, x, y, dragging: false, chosen }
    if (chosen) choose(key)
  }

  // or the browser steals the focus from the panel
  const keepFocus = (event: MouseEvent) => event.preventDefault()

  function move(event: PointerEvent) {
    const { x, y } = spot(event)
    if (!held) {
      canvas.style.cursor = sim?.at(x, y) ? 'grab' : ''
      return
    }
    if (Math.hypot(x - held.x, y - held.y) > DRAG_FROM) held.dragging = true
    if (!held.dragging || stillness.matches) return
    canvas.style.cursor = 'grabbing'
    sim?.drag(held.key, x, y)
    show()
  }

  function release() {
    const was = held
    held = null
    canvas.style.cursor = ''
    sim?.drop()
    show()
    return was
  }

  function letGo() {
    const was = release()
    if (!was || !sim) return
    if (!was.dragging) sim.poke(was.key, was.x, was.y)
    show()
    if (was.key === LITTLE) return was.dragging || onlittle(scene.looks.get(LITTLE)?.keys ?? [])
    if (!was.chosen) choose(was.key)
  }
</script>

<div class="flex min-h-0 flex-col pr-14.5">
  <div class="mx-auto h-7.5 w-[74%] flex-none rounded-t-[10px] rounded-b-sm bg-lid inset-shadow-[0_-9px_0] inset-shadow-shade/20">
    <div class="mt-1.75 ml-4 h-1.5 w-1/4 rounded-full bg-shine/60"></div>
  </div>
  <div class="mx-auto h-4 w-[68%] flex-none border-x-4 border-rim bg-inside inset-shadow-[0_7px_0] inset-shadow-shade/15"></div>
  <div class="relative min-h-0 flex-1 rounded-t-[46px] rounded-b-[54px] border-4 border-rim bg-inside">
    <div bind:this={tank} class={['absolute inset-0 overflow-hidden rounded-t-[42px] rounded-b-[50px]', !snapshot.dockerOk && 'grayscale']}>
      <!-- still lets phones scroll -->
      <canvas
        bind:this={canvas}
        aria-hidden="true"
        class="size-full touch-pan-y"
        onpointerdown={press}
        onmousedown={keepFocus}
        onpointermove={move}
        onpointerup={letGo}
        onpointercancel={release}
      ></canvas>
      <!-- glass, on top of the jellies -->
      <div class="pointer-events-none absolute inset-0 rounded-t-[42px] rounded-b-[50px] inset-shadow-[-13px_-9px_0] inset-shadow-shade/10"></div>
      <div class="pointer-events-none absolute top-12 left-3.5 h-22 w-2 rounded-full bg-shine/30"></div>
      <div class="pointer-events-none absolute top-37 left-3.5 h-4 w-2 rounded-full bg-shine/30"></div>
    </div>
    {#each marks(snapshot.host.memTotal) as mark (mark)}
      <div data-mark class="absolute left-full w-4 border-t-3 border-rim" style:bottom="{(mark / snapshot.host.memTotal) * 100}%">
        <span class="absolute -top-[0.75em] left-5.25 text-sm font-medium whitespace-nowrap text-soft">{bytes(mark)}</span>
      </div>
    {/each}
  </div>
</div>
