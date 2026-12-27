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
  const BEFORE_MARKER = 2 * 60_000
  const EVERYTHING = ''

  type Row = LogLine & { id: number }

  let list: HTMLDivElement
  let lines = $state.raw<Row[]>([])
  let unreadable = $state.raw<Logs['unreadable']>([])
  let error = $state('')
  let busy = $state(true)
  let only = $state(EVERYTHING)
  // list is full, there are newer lines
  let paused = $state(false)
  let olderLeft = $state(false)

  let ids = 0
  let atEnd = true
  let loadingOlder = false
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
      const from = marker && !atEndWanted ? { from: marker.at - BEFORE_MARKER } : {}
      const found = await api.logs(of, from)
      if (closed) return
      lines = numbered(found.lines)
      unreadable = found.unreadable
      olderLeft = lines.length > 0
    } catch (failed) {
      if (!closed) error = (failed as Error).message
      return
    } finally {
      busy = false
    }
    if (!lines.length && !unreadable.length) onempty?.()
    follow()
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
    atEnd = isAtEnd()
  }

  const isAtEnd = () => list.scrollTop + list.clientHeight >= list.scrollHeight - 20

  function follow() {
    clearTimeout(timer)
    socket?.close()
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

  async function take(some: LogLine[]) {
    const added = fresh(some)
    if (!added.length || paused) return
    const all = [...lines, ...added].sort((a, b) => a.at - b.at)
    if (all.length > MOST && !atEnd) {
      paused = true
      socket?.close()
      return
    }
    lines = all.slice(-MOST)
    await tick()
    if (atEnd && !closed) toEnd()
  }

  async function older() {
    if (loadingOlder || !olderLeft || !lines.length) return
    loadingOlder = true
    try {
      const added = fresh((await api.logs(of, { before: lines[0].at + 1 })).lines)
      if (closed) return
      olderLeft = added.length > 0
      const height = list.scrollHeight
      const all = [...added, ...lines]
      if (all.length > MOST) {
        paused = true
        socket?.close()
      }
      lines = all.slice(0, MOST)
      await tick()
      if (closed) return
      list.scrollTop += list.scrollHeight - height
    } catch {
      // retries on the next scroll
    } finally {
      loadingOlder = false
    }
  }

  function scrolled() {
    atEnd = isAtEnd()
    if (list.scrollTop < 40) older()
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

<div class="grid gap-2">
  {#if containers.length > 1 || paused || (olderLeft && !saved)}
    <div class="flex flex-wrap items-center gap-x-4 gap-y-1">
      {#if containers.length > 1}
        <label>
          show
          <select bind:value={only} class="rounded-lg border-2 border-rim bg-inside px-2 py-0.5">
            <option value={EVERYTHING}>everything</option>
            {#each containers as container (container)}<option value={container}>{short(container, of)}</option>{/each}
          </select>
        </label>
      {/if}
      {#if olderLeft && !saved}<button class="link" onclick={older}>older lines</button>{/if}
      {#if paused}<button class="link" onclick={newest}>show the newest</button>{/if}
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
    class="relative max-h-[min(26rem,65dvh)] overflow-auto overscroll-contain font-mono text-[12.5px]/[1.75] [overflow-anchor:none]"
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
