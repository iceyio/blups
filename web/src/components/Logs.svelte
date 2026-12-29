<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import { api, type LogLine, type Logs } from '../lib/api'
  import { seconds } from '../lib/format'
  import { decode, live, socketTo } from '../lib/live.svelte'
  import { short } from '../lib/words'
  import Menu from './Menu.svelte'

  type Props = {
    of: string
    marker: { at: number; text: string } | null
    // start at the marker instead of the end
    jump?: boolean
    // saved lines, if docker's logs don't go back far enough
    saved?: (found: LogLine[]) => Promise<LogLine[]>
    // project was removed, so no more logs
    gone?: boolean
    // more than one container, reserves space for the filter
    several?: boolean
  }
  let { of, marker, jump = false, saved, gone = false, several = false }: Props = $props()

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
  let loading = $state(false)
  let atTop = $state(false)
  let away = $state(false)
  let waiting: LogLine[] = []
  let resting: ReturnType<typeof setTimeout> | undefined
  let socket: WebSocket | undefined
  let timer: ReturnType<typeof setTimeout> | undefined
  let closed = false

  const containers = $derived([...new Set(lines.map((line) => line.container))].sort())
  const rows = $derived.by(() => {
    const seen: (Row | { id: 'marker' })[] = only === EVERYTHING ? [...lines] : lines.filter((line) => line.container === only)
    // don't show the marker on its own
    if (marker && (lines.length || !(busy || error))) {
      const place = seen.findIndex((line) => 'at' in line && line.at >= marker.at)
      // if it's first, it probably belongs further up
      if (jump || place !== 0 || !olderLeft) seen.splice(place < 0 ? seen.length : place, 0, { id: 'marker' })
    }
    return seen
  })

  const nameOf = (container: string) => (container === EVERYTHING ? 'all' : short(container, of))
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
      const nothing: Logs = { lines: [], unreadable: [], more: false }
      const found = gone ? nothing : await api.logs(of, marker && !atEndWanted ? { around: marker.at } : {})
      const kept = marker && (!atEndWanted || !found.lines.length) ? await saved?.(found.lines) : undefined
      if (closed) return
      lines = numbered(found.lines)
      if (kept?.length) lines = [...fresh(kept), ...lines].sort((a, b) => a.at - b.at)
      paused = found.more
      unreadable = found.unreadable
      olderLeft = found.lines.length > 0
      // show the button first so it doesn't push the marker away
      atTop = true
    } catch (failed) {
      if (!closed) error = (failed as Error).message
      return
    } finally {
      busy = false
    }
    if (!paused && !gone) follow()
    await tick()
    if (closed) return
    if (!atEndWanted) toMarker()
    else toEnd()
    look()
  }
  // set once the user jumps to the newest lines
  let atEndWanted = untrack(() => !jump)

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

  function look() {
    atTop = list.scrollTop < 40
    away = list.scrollHeight - list.scrollTop - list.clientHeight > list.clientHeight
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
    if (closed) return
    if (atEnd) toEnd()
    look()
  }

  function pause() {
    paused = true
    socket?.close()
  }

  async function older() {
    if (loading || !olderLeft || !lines.length) return
    loading = true
    try {
      const { at } = lines[0]
      const found = (await api.logs(of, { before: at + 1 })).lines
      let added = fresh(found)
      // more lines in 1ms than one response holds. a single one is the line we already have
      if (!added.length && found.length > 1) added = fresh((await api.logs(of, { before: at })).lines)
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
    // scroll can fire after unmount
    if (closed) return
    look()
    const own = list.scrollTop === placed
    placed = -1
    if (own) return
    atEnd = isAtEnd()
    if (atTop) older()
    else if (atEnd) newer()
  }

  function latest() {
    atEndWanted = atEnd = true
    // the button disappears, keep the focus
    list.focus({ preventScroll: true })
    if (paused) return load()
    toEnd()
    look()
  }

  const filtered = $derived(containers.length > 1 || (several && busy))
  const offerOlder = $derived(olderLeft && atTop && !loading)
  $effect(() => {
    void only
    untrack(() => busy || look())
  })

  onMount(() => {
    load()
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
  {#if filtered || paused || offerOlder}
    <div class="flex flex-wrap items-center gap-x-5 gap-y-2">
      {#if filtered}
        <div class="mr-auto flex items-center gap-2">
          <span aria-hidden="true">show</span>
          <Menu
            label="show {nameOf(only)}"
            class="flex max-w-60 items-center gap-2.5 rounded-xl border-2 border-rim bg-inside px-3 py-1.5 hover:bg-page/50"
          >
            {#snippet button()}
              <span class="truncate">{nameOf(only)}</span>
              <svg viewBox="0 0 12 8" aria-hidden="true" class="w-3 flex-none fill-none stroke-ink" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m2 2 4 4 4-4" /></svg>
            {/snippet}
            {#snippet items(close)}
              {#each [EVERYTHING, ...containers] as one (one)}
                <button class="menu-item wrap-anywhere" aria-pressed={only === one} onclick={() => ((only = one), close())}>{nameOf(one)}</button>
              {/each}
            {/snippet}
          </Menu>
        </div>
      {/if}
      {#if offerOlder}<button class="link" onclick={older}>load older logs</button>{/if}
      {#if paused}<button class="link" onclick={newer}>load newer logs</button>{/if}
    </div>
  {/if}
  {#each unreadable as { container, driver } (container)}
    <p>docker can't read logs from {short(container, of)} (driver: {driver}).</p>
  {/each}
  {#if error}
    <p role="alert">{error} <button class="link" onclick={load}>try again</button></p>
  {:else if !busy && !lines.length && !unreadable.length}
    <p class="text-soft">{gone ? 'no log lines were saved.' : 'no log lines yet.'}</p>
  {/if}
  <!-- keeps the scrollbar out of the round corners -->
  <div
    class={[
      'relative flex flex-col rounded-2xl border-2 border-rim bg-page/20 py-2.5 inset-shadow-[0_6px_0] inset-shadow-shade/20 outline-offset-2 outline-ink has-[[role=log]:focus-visible]:outline-3 wide:min-h-0 wide:flex-1',
      !busy && !rows.length && 'hidden',
      // full height while loading so nothing jumps
      busy && !lines.length && 'h-[calc(min(26rem,65dvh)+1.5rem)] wide:h-auto',
    ]}
  >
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
    class="relative max-h-[min(26rem,65dvh)] overflow-auto overscroll-contain px-3.5 font-mono text-[12.5px]/[1.75] outline-none [overflow-anchor:none] wide:max-h-none wide:min-h-0 wide:flex-1"
  >
    {#each rows as row (row.id)}
      {#if row.id === 'marker'}
        <div data-marker class="my-1 w-max scroll-my-16 bg-mark px-2 font-bold whitespace-pre text-mark-ink">{marker?.text}</div>
      {:else if 'text' in row}
        <div class={['w-max whitespace-pre', row.err && 'font-bold text-bad']}>{seconds(row.at)}  {#if containers.length > 1}{short(row.container, of).padEnd(7)} {/if}<span data-text>{row.text}</span>{#if row.cut}<span class="text-soft"> (cut)</span>{/if}</div>
      {/if}
    {/each}
  </div>
    {#if busy || loading}
      <p class="late pointer-events-none absolute inset-x-0 top-3 mx-auto w-max rounded-full bg-inside px-3 py-0.5 text-soft">loading logs</p>
    {/if}
    {#if away || paused}
      <button class="button button-main absolute right-5 bottom-4 flex items-center gap-2" onclick={latest}>
        latest
        <svg viewBox="0 0 14 16" aria-hidden="true" class="w-3 fill-none stroke-current" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M7 2v12M2 9l5 5 5-5" /></svg>
      </button>
    {/if}
  </div>
</div>
