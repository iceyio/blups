<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import { api, type LogLine, type Logs } from '../lib/api'
  import { seconds } from '../lib/format'
  import { decode, live, socketTo } from '../lib/live.svelte'
  import { short } from '../lib/words'

  type Props = {
    of: string
    marker: { at: number; text: string } | null
    // saved lines, otherwise live from docker
    saved?: LogLine[]
    onempty?: () => void
  }
  let { of, marker, saved, onempty }: Props = $props()

  const MOST = 5000
  // ms, busy projects send a lot of messages
  const DRAW_EVERY = 200
  const EVERYTHING = ''

  type Row = LogLine & { id: number }

  let list: HTMLDivElement
  let lines = $state.raw<Row[]>([])
  let unreadable = $state.raw<Logs['unreadable']>([])
  let error = $state('')
  let busy = $state(true)
  let only = $state(EVERYTHING)
  // there are newer lines we haven't loaded, so don't append live ones
  let paused = $state(false)
  let olderLeft = $state(false)

  let ids = 0
  let atEnd = true
  // last scroll position we set ourselves
  let placed = -1
  let loading = false
  let waiting: LogLine[] = []
  let resting: ReturnType<typeof setTimeout> | undefined
  let socket: WebSocket | undefined
  let timer: ReturnType<typeof setTimeout> | undefined
  let closed = false

  const containers = $derived([...new Set(lines.map((line) => line.container))].sort())
  const rows = $derived.by(() => {
    const seen: (Row | { id: 'marker' })[] = only === EVERYTHING ? [...lines] : lines.filter((line) => line.container === only)
    if (marker) {
      const place = seen.findIndex((line) => 'at' in line && line.at >= marker.at)
      seen.splice(place < 0 ? seen.length : place, 0, { id: 'marker' })
    }
    return seen
  })

  const numbered = (some: LogLine[]): Row[] => some.map((line) => ({ ...line, id: ids++ }))

  // requests overlap by 1ms, so drop duplicates
  function fresh(some: LogLine[]): Row[] {
    const same = (line: LogLine) => `${line.at} ${line.container} ${line.text}`
    const from = Math.min(...some.map((line) => line.at))
    const to = Math.max(...some.map((line) => line.at))
    const known = new Set(lines.filter((line) => line.at >= from && line.at <= to).map(same))
    return numbered(some.filter((line) => !known.has(same(line))))
  }

  const toEnd = () => (list.scrollTop = list.scrollHeight)

  async function load() {
    busy = true
    error = ''
    paused = false
    try {
      const found = await api.logs(of, marker && !atEndWanted ? { around: marker.at } : {})
      if (closed) return
      lines = numbered(found.lines)
      paused = found.more
      unreadable = found.unreadable
      olderLeft = lines.length > 0
    } catch (failed) {
      if (!closed) error = (failed as Error).message
      return
    } finally {
      busy = false
    }
    if (!lines.length && !unreadable.length) onempty?.()
    if (!paused) follow()
    await tick()
    if (closed) return
    if (!atEndWanted) toMarker()
    else toEnd()
  }
  // set once the user jumps to the newest lines
  let atEndWanted = false

  function toMarker() {
    const mark = list?.querySelector<HTMLElement>('[data-marker]')
    if (!mark) return toEnd()
    list.scrollTop = Math.max(0, mark.offsetTop - list.clientHeight / 3)
    // the panel can be shorter than the list
    mark.scrollIntoView({ block: 'nearest' })
    // new lines would scroll it away
    atEnd = false
    placed = list.scrollTop
  }

  const isAtEnd = () => list.scrollTop + list.clientHeight >= list.scrollHeight - 20

  function follow() {
    clearTimeout(timer)
    socket?.close()
    waiting = []
    const from = lines.at(-1)?.at
    const mine = socketTo(`/projects/${encodeURIComponent(of)}/logs/live${from === undefined ? '' : `?from=${from}`}`)
    socket = mine
    mine.addEventListener('message', ({ data }) => {
      if (mine === socket) take(decode<LogLine[]>(data))
    })
    mine.addEventListener('close', () => {
      if (mine === socket && !closed && !paused) timer = setTimeout(follow, 3000)
    })
  }

  function take(some: LogLine[]) {
    waiting = [...waiting, ...some].slice(-MOST - 1)
    if (!resting) draw()
  }

  async function draw() {
    resting = waiting.length ? setTimeout(draw, DRAW_EVERY) : undefined
    const added = fresh(waiting)
    waiting = []
    if (!added.length || paused) return
    const all = [...lines, ...added].sort((a, b) => a.at - b.at)
    if (all.length > MOST && !atEnd) return pause()
    lines = all.slice(-MOST)
    await tick()
    if (atEnd && !closed) toEnd()
  }

  function pause() {
    paused = true
    socket?.close()
  }

  async function older() {
    if (loading || !olderLeft || !lines.length) return
    loading = true
    try {
      const added = fresh((await api.logs(of, { before: lines[0].at + 1 })).lines)
      if (closed) return
      olderLeft = added.length > 0
      const height = list.scrollHeight
      const all = [...added, ...lines]
      if (all.length > MOST) pause()
      lines = all.slice(0, MOST)
      await tick()
      if (closed) return
      list.scrollTop += list.scrollHeight - height
    } catch {
      // retries on the next scroll
    } finally {
      loading = false
    }
  }

  async function newer() {
    const last = lines.at(-1)
    if (loading || !paused || !last) return
    loading = true
    try {
      let found = await api.logs(of, { from: last.at })
      let added = fresh(found.lines)
      if (!added.length && found.more) {
        // more lines in 1ms than one response holds
        found = await api.logs(of, { from: last.at + 1 })
        added = fresh(found.lines)
      }
      // user may have jumped to the end by now
      if (closed || last !== lines.at(-1)) return
      const { scrollTop, scrollHeight } = list
      const kept = lines.slice(Math.max(0, lines.length + added.length - MOST))
      if (kept.length < lines.length) {
        olderLeft = true
        lines = kept
        await tick()
        if (closed) return
        list.scrollTop = scrollTop - (scrollHeight - list.scrollHeight)
      }
      lines = [...kept, ...added]
      paused = found.more
      atEnd = false
      if (!paused) follow()
    } catch {
      // retries on the next scroll
    } finally {
      loading = false
    }
  }

  function scrolled() {
    const own = list.scrollTop === placed
    placed = -1
    if (own) return
    atEnd = isAtEnd()
    if (list.scrollTop < 40) older()
    else if (atEnd) newer()
  }

  function newest() {
    atEndWanted = atEnd = true
    load()
  }

  onMount(() => {
    if (saved) {
      lines = numbered(saved)
      busy = false
      tick().then(() => closed || toMarker())
    } else {
      load()
    }
    return () => {
      closed = true
      clearTimeout(timer)
      clearTimeout(resting)
      socket?.close()
    }
  })

  // reconnected, so the old stream may be dead
  let connection = live.opened
  $effect(() => {
    if (live.opened === connection) return
    connection = live.opened
    untrack(() => socket && !paused && follow())
  })
</script>

<div class="flex flex-col gap-3 wide:min-h-0 wide:flex-1">
  {#if containers.length > 1 || paused || (olderLeft && !saved)}
    <div class="flex flex-wrap items-center gap-2">
      {#if containers.length > 1}
        <label class="mr-auto flex items-center gap-2">
          show
          <select bind:value={only} class="rounded-xl border-2 border-rim bg-inside px-2.5 py-1.5">
            <option value={EVERYTHING}>everything</option>
            {#each containers as container (container)}<option value={container}>{short(container, of)}</option>{/each}
          </select>
        </label>
      {/if}
      {#if olderLeft && !saved}<button class="button" onclick={older}>older lines</button>{/if}
      {#if paused}<button class="button" onclick={newer}>newer lines</button>{/if}
      {#if paused}<button class="button" onclick={newest}>show the newest</button>{/if}
    </div>
  {/if}
  {#each unreadable as { container, driver } (container)}
    <p>docker can't read logs from {short(container, of)} (driver: {driver}).</p>
  {/each}
  {#if error}
    <p role="alert">{error} <button class="link" onclick={load}>try again</button></p>
  {:else if !busy && !lines.length && !unreadable.length}
    <p class="text-soft">{saved ? 'no log lines were saved.' : 'no log lines yet.'}</p>
  {/if}
  <!-- focusable so arrow keys scroll it -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    bind:this={list}
    role="log"
    aria-label="logs"
    aria-live="off"
    aria-busy={busy}
    tabindex="0"
    onscroll={scrolled}
    class="relative max-h-[min(26rem,65dvh)] overflow-auto overscroll-contain font-mono text-[12.5px]/[1.75] [overflow-anchor:none] wide:max-h-none wide:min-h-0 wide:flex-1"
  >
    {#each rows as row (row.id)}
      {#if row.id === 'marker'}
        <div data-marker class="my-1 w-max scroll-my-16 bg-mark px-2 font-bold whitespace-pre text-mark-ink">{marker?.text}</div>
      {:else if 'text' in row}
        <div class={['w-max whitespace-pre', row.err && 'font-bold text-bad']}>{seconds(row.at)}  {#if containers.length > 1}{short(row.container, of).padEnd(7)} {/if}<span data-text>{row.text}</span>{#if row.cut}<span class="text-soft"> (cut)</span>{/if}</div>
      {/if}
    {/each}
  </div>
</div>
