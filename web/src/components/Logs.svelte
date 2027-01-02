<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import type { LogLine } from '../lib/api'
  import { seconds } from '../lib/format'
  import { live } from '../lib/live.svelte'
  import { LogFeed, type Row } from '../lib/log-feed.svelte'
  import { short } from '../lib/words'
  import Menu from './Menu.svelte'

  type Props = {
    projectKey: string
    marker: { at: number; text: string } | null
    // start at the marker instead of the end
    jump?: boolean
    savedLines?: (found: LogLine[]) => Promise<LogLine[]>
    // project was removed, so no more logs
    gone?: boolean
    // more than one container, reserves space for the filter
    several?: boolean
    onlatest?: () => void
  }
  let { projectKey, marker, jump = false, savedLines, gone = false, several = false, onlatest }: Props = $props()

  const ALL = ''

  let list: HTMLDivElement
  let filter = $state(ALL)
  let query = $state('')
  let atTop = $state(false)
  let farFromEnd = $state(false)
  let atEnd = true
  // last scroll position we set ourselves
  let ownScroll = -1
  let closed = false
  // set once the user jumps to the newest lines
  let startAtEnd = untrack(() => !jump)

  const feed = untrack(() => new LogFeed(projectKey, { isAtEnd: () => atEnd, onAppend: appended, holdPosition }))

  const containers = $derived([...new Set(feed.lines.map((line) => line.container))].sort())
  const needle = $derived(query.toLowerCase())
  const rows = $derived.by(() => {
    let visible: (Row | { id: 'marker' })[] = filter === ALL ? [...feed.lines] : feed.lines.filter((line) => line.container === filter)
    if (needle) visible = visible.filter((line) => 'text' in line && line.text.toLowerCase().includes(needle))
    // don't show the marker on its own
    if (marker && (visible.length > 0 || (!needle && (feed.lines.length || !(feed.busy || feed.error))))) {
      const place = visible.findIndex((line) => 'at' in line && line.at >= marker.at)
      // if it's first, it probably belongs further up
      if (!startAtEnd || place !== 0 || !feed.hasOlder) visible.splice(place < 0 ? visible.length : place, 0, { id: 'marker' })
    }
    return visible
  })

  const nameOf = (container: string) => (container === ALL ? 'all' : short(container, projectKey))

  async function load() {
    const loaded = await feed.load({
      around: marker && !startAtEnd ? marker.at : undefined,
      gone,
      savedLines: marker ? savedLines : undefined,
    })
    if (!loaded) return
    // show the button first so it doesn't push the marker away
    atTop = true
    await tick()
    if (closed) return
    if (startAtEnd) scrollToEnd()
    else scrollToMarker()
    measure()
  }

  async function loadNewer() {
    if (await feed.loadNewer()) atEnd = false
  }

  async function appended() {
    await tick()
    if (closed) return
    if (atEnd) scrollToEnd()
    measure()
  }

  async function holdPosition(change: () => void) {
    const { scrollTop, scrollHeight } = list
    change()
    await tick()
    if (!closed) list.scrollTop = scrollTop + list.scrollHeight - scrollHeight
  }

  const scrollToEnd = () => (list.scrollTop = list.scrollHeight)

  function scrollToMarker() {
    const mark = list.querySelector<HTMLElement>('[data-marker]')
    if (!mark) return scrollToEnd()
    list.scrollTop = Math.max(0, mark.offsetTop - list.clientHeight / 3)
    // the panel can be shorter than the list
    mark.scrollIntoView({ block: 'nearest' })
    // new lines would scroll it away
    atEnd = false
    ownScroll = list.scrollTop
  }

  function measure() {
    atTop = list.scrollTop < 40
    farFromEnd = list.scrollHeight - list.scrollTop - list.clientHeight > list.clientHeight
  }

  function scrolled() {
    // scroll can fire after unmount
    if (closed) return
    measure()
    const byUs = list.scrollTop === ownScroll
    ownScroll = -1
    if (byUs) return
    atEnd = list.scrollTop + list.clientHeight >= list.scrollHeight - 20
    // short lists are at both ends
    if (atEnd) loadNewer()
    else if (atTop) feed.loadOlder()
  }

  function latest() {
    startAtEnd = atEnd = true
    onlatest?.()
    // the button disappears, keep the focus
    list.focus({ preventScroll: true })
    if (feed.paused) return load()
    scrollToEnd()
    measure()
  }

  const showFilter = $derived(containers.length > 1 || (several && feed.busy))
  const showSearch = $derived(feed.lines.length > 0 || query !== '' || (!gone && feed.busy))
  const offerOlder = $derived(feed.hasOlder && atTop && !feed.loadingMore)
  $effect(() => {
    void filter
    void query
    untrack(() => feed.busy || measure())
  })

  onMount(() => {
    load()
    return () => {
      closed = true
      feed.close()
    }
  })

  // reconnected, so the old stream may be dead
  let connection = live.opened
  $effect(() => {
    if (live.opened === connection) return
    connection = live.opened
    untrack(() => feed.reconnect())
  })
</script>

<div class="flex flex-col gap-3 wide:min-h-0 wide:flex-1">
  {#if showFilter || showSearch || feed.paused || offerOlder}
    <div class="flex flex-wrap items-center gap-x-5 gap-y-2">
      {#if showFilter || showSearch}
        <div class="mr-auto flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-2">
          {#if showFilter}
            <div class="flex items-center gap-2">
              <span aria-hidden="true">show</span>
              <Menu
                label="show {nameOf(filter)}"
                class="flex max-w-60 items-center gap-2.5 rounded-xl border-2 border-rim bg-inside px-3 py-1.5 hover:bg-page/50"
              >
                {#snippet button()}
                  <span class="truncate">{nameOf(filter)}</span>
                  <svg viewBox="0 0 12 8" aria-hidden="true" class="w-3 flex-none fill-none stroke-ink" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m2 2 4 4 4-4" /></svg>
                {/snippet}
                {#snippet items(close)}
                  {#each [ALL, ...containers] as container (container)}
                    <button class="menu-item wrap-anywhere" aria-pressed={filter === container} onclick={() => ((filter = container), close())}>{nameOf(container)}</button>
                  {/each}
                {/snippet}
              </Menu>
            </div>
          {/if}
          {#if showSearch}
            <div class="relative min-w-36 flex-1 sm:max-w-60">
              <input
                type="text"
                aria-label="filter logs"
                placeholder="filter logs"
                autocapitalize="off"
                spellcheck="false"
                bind:value={query}
                onkeydown={(event) => event.key === 'Escape' && query && (query = '')}
                class="field pr-8 placeholder:text-soft"
              />
              {#if query}
                <button
                  type="button"
                  aria-label="clear filter"
                  class="absolute top-1/2 right-1.5 grid size-7 -translate-y-1/2 place-content-center rounded-full hover:bg-page/50"
                  onclick={() => (query = '')}
                >
                  <svg viewBox="0 0 12 12" aria-hidden="true" class="size-3 fill-none stroke-ink" stroke-width="2.4" stroke-linecap="round"><path d="M1.5 1.5l9 9M10.5 1.5l-9 9" /></svg>
                </button>
              {/if}
            </div>
          {/if}
        </div>
      {/if}
      {#if offerOlder}<button class="link" onclick={() => feed.loadOlder()}>load older logs</button>{/if}
      {#if feed.paused}<button class="link" onclick={loadNewer}>load newer logs</button>{/if}
    </div>
  {/if}
  {#each feed.unreadable as { container, driver } (container)}
    <p>docker can't read logs from {short(container, projectKey)} (driver: {driver}).</p>
  {/each}
  {#if feed.error}
    <p role="alert">{feed.error} <button class="link" onclick={load}>try again</button></p>
  {:else if !feed.busy && !feed.lines.length && !feed.unreadable.length}
    <p class="text-soft">{gone ? 'no log lines were saved.' : 'no log lines yet.'}</p>
  {:else if !feed.busy && feed.lines.length > 0 && !rows.length}
    <p class="text-soft">no matching log lines.</p>
  {/if}
  <!-- keeps the scrollbar out of the round corners -->
  <div
    class={[
      'relative flex flex-col rounded-2xl border-2 border-rim bg-page/20 py-2.5 inset-shadow-[0_6px_0] inset-shadow-shade/20 outline-offset-2 outline-ink has-[[role=log]:focus-visible]:outline-3 wide:min-h-0 wide:flex-1',
      !feed.busy && !rows.length && 'hidden',
      // full height while loading so nothing jumps
      feed.busy && !feed.lines.length && 'h-[calc(min(26rem,65dvh)+1.5rem)] wide:h-auto',
    ]}
  >
  <!-- focusable so arrow keys scroll it -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    bind:this={list}
    role="log"
    aria-label="logs"
    aria-live="off"
    aria-busy={feed.busy}
    tabindex="0"
    onscroll={scrolled}
    class="relative max-h-[min(26rem,65dvh)] overflow-auto overscroll-contain px-3.5 font-mono text-[12.5px]/[1.75] outline-none [overflow-anchor:none] wide:max-h-none wide:min-h-0 wide:flex-1"
  >
    {#each rows as row (row.id)}
      {#if row.id === 'marker'}
        <div data-marker class="my-1 w-max scroll-my-16 bg-mark px-2 font-bold whitespace-pre text-mark-ink">{marker?.text}</div>
      {:else if 'text' in row}
        <div class={['w-max whitespace-pre', row.err && 'font-bold text-bad']}>{seconds(row.at)}  {#if containers.length > 1}{short(row.container, projectKey).padEnd(7)} {/if}<span data-text>{row.text}</span>{#if row.cut}<span class="text-soft"> (cut)</span>{/if}</div>
      {/if}
    {/each}
  </div>
    {#if feed.busy || feed.loadingMore}
      <p class="late pointer-events-none absolute inset-x-0 top-3 mx-auto w-max rounded-full bg-inside px-3 py-0.5 text-soft">loading logs</p>
    {/if}
    {#if farFromEnd || feed.paused}
      <button class="button button-main absolute right-5 bottom-4 flex items-center gap-2" onclick={latest}>
        latest
        <svg viewBox="0 0 14 16" aria-hidden="true" class="w-3 fill-none stroke-current" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M7 2v12M2 9l5 5 5-5" /></svg>
      </button>
    {/if}
  </div>
</div>
