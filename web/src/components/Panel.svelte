<script lang="ts">
  import { tick, untrack } from 'svelte'
  import { api, type Change, type ContainerNow, type Incident, type LogLine, type ProjectNow } from '../lib/api'
  import { bytes } from '../lib/format'
  import { type Alert, toasts } from '../lib/toasts.svelte'
  import { answered, facts, mark, short, stats, trouble } from '../lib/words'
  import Dialog from './Dialog.svelte'
  import Logs from './Logs.svelte'
  import Menu from './Menu.svelte'

  type Props = {
    of: string
    name: string
    // `null` once it's removed
    project: ProjectNow | null
    now: number
    memKnown: boolean
    onhide?: () => void
    onclose?: () => void
  }
  let { of, name, project, now, memKnown, onhide, onclose }: Props = $props()

  // same as `LOGS_AROUND` in world.rs
  const AROUND = 2 * 60_000

  let incidents = $state.raw<Incident[]>([])
  let known: Promise<Incident[]> = Promise.resolve([])
  let listed = $state<'loading' | 'yes' | 'failed'>('loading')
  // alert picked by the user
  let chosen = $state.raw<Incident | null>(null)
  // bumped on every jump, so the same alert works twice
  let jumps = $state(0)
  let error = $state('')
  let said = $state('')

  let asked = $state<'alerts' | 'settings' | null>(null)
  let dialog = $state<Dialog>()

  let urlField = $state<HTMLInputElement>()
  let typed = $state<{ name?: string; url?: string; color?: number }>({})

  // lines from the same ms as the crash go before it
  const markOf = (incident: Incident) => ({ at: incident.start + (incident.kind === 'crash' ? 1 : 0), text: mark(incident, now) })

  const fell = $derived(project?.problems.some((problem) => problem.kind === 'fellOver') ?? false)
  const untimed = $derived(project?.presence === 'running' && ['noUrl', 'unproven'].includes(project.speed.state))
  const marker = $derived(project?.marker ?? null)
  const current = $derived(incidents.find((incident) => incident.start === marker) ?? null)
  const unread = $derived(incidents.filter(({ read }) => !read).length)
  const markerNow = $derived(marker === null ? null : current ? markOf(current) : { at: marker, text: 'alert started' })
  const most = $derived(Math.max(1, ...(project?.containers ?? []).map((container) => container.mem)))
  const containers = $derived((project?.containers ?? []).toSorted((a, b) => b.mem - a.mem))

  // reload the incidents when this changes
  const troubles = $derived(JSON.stringify([marker, project?.problems.map((problem) => problem.kind)]))
  $effect(() => {
    void troubles
    untrack(load)
  })

  function load() {
    known = api.incidents(of)
    known.then(
      (found) => ((incidents = found), (listed = 'yes')),
      (failed) => ((listed = 'failed'), fail(failed)),
    )
  }

  // dialogs cover the toasts, so show the error inside
  function fail({ message }: Error) {
    if (project && asked) error = message
    else toasts.add(message)
  }

  async function attempt<T>(work: Promise<T>): Promise<T | undefined> {
    error = said = ''
    try {
      return await work
    } catch (failed) {
      fail(failed as Error)
    }
  }

  function goTo(incident: Incident) {
    chosen = incident
    jumps++
    dialog?.close()
    if (incident.read) return
    incidents = incidents.map((one) => (one.id === incident.id ? { ...one, read: true } : one))
    attempt(api.read(incident.id))
  }

  // called from a toast
  export async function open({ kind, container }: Alert) {
    // the first load may not have it yet
    await known.catch(() => {})
    const found = await attempt(api.incidents(of))
    if (!found) return
    incidents = found
    listed = 'yes'
    const incident = found.find((one) => one.kind === kind && (container === null || one.container === container))
    if (incident) goTo(incident)
  }

  // docker deletes logs with the container, so use the saved ones
  async function saved(found: LogLine[]): Promise<LogLine[]> {
    const incident = chosen ?? (await known.catch(() => [])).find(({ start }) => start === marker)
    if (!incident) return []
    const { at } = markOf(incident)
    const { id, container } = incident
    // no container to compare, so check for lines near the alert
    const has = (line: LogLine) => (container === null ? line.at >= at - AROUND : line.container === container)
    if (found.some((line) => line.at <= at && has(line))) return []
    return (await attempt(api.incident(id)))?.lines ?? []
  }

  // removed projects go back to their alert list first
  const back = () => (project || !chosen ? onclose?.() : (chosen = null))

  function ask(what: typeof asked) {
    error = said = ''
    typed = {}
    asked = what
  }

  async function change(what: Change) {
    const work = attempt(api.change(of, what))
    // the server checks the url first, can take a few seconds
    said = 'saving'
    const done = await work
    said = ''
    if (!done) return
    said = done.check ? answered(done.check) : 'saved.'
    if (what.name === null) typed = {}
    if (what.hidden) onhide?.()
  }

  async function askForUrl() {
    ask('settings')
    await tick()
    urlField?.focus()
  }

  function stateOf({ state, exitCode }: ContainerNow): string {
    if (state !== 'exited' && state !== 'dead') return state
    return exitCode ? `exited with code ${exitCode}` : 'finished'
  }
</script>

{#snippet troubleList()}
  <ul class="-mx-3 grid">
    {#each incidents as incident (incident.id)}
      <li>
        <button
          class={['flex w-full items-baseline justify-between gap-4 rounded-xl px-3 py-3 text-left hover:bg-page/50', !incident.read && 'font-semibold']}
          aria-current={chosen?.id === incident.id}
          onclick={() => goTo(incident)}
        >
          <span class="flex items-baseline gap-2.5">
            {#if !incident.read}<i class="size-2.5 flex-none rounded-full bg-ink"><span class="sr-only">unread: </span></i>{/if}
            {trouble(incident, now)}
          </span>
          <span aria-hidden="true" class="link whitespace-nowrap">see logs</span>
        </button>
      </li>
    {:else}
      <li class="px-3 text-soft">
        {#if listed === 'yes'}
          no alerts so far.
        {:else if listed === 'loading'}
          <span class="late">loading alerts</span>
        {:else}
          the alerts did not load. <button class="link" onclick={() => ((listed = 'loading'), (error = ''), load())}>try again</button>
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet problem()}
  {#if error}<p role="alert" class="mt-4 font-semibold text-bad">{error}</p>{/if}
{/snippet}

<section aria-label={name} class="flex flex-col rounded-3xl bg-inside py-3 shadow-[0_7px_0] shadow-shade/30 wide:h-full wide:py-4">
  <!-- keeps the scrollbar out of the round corners -->
  <div data-scrolls class="flex flex-col px-4.5 py-2 wide:min-h-0 wide:flex-1 wide:overflow-auto wide:px-7">
  <div class="mb-2 flex items-center justify-between gap-4">
    {#if onclose}
      <button class="-ml-3 flex items-center gap-2 rounded-full py-1.5 pr-4 pl-3 font-medium hover:bg-page/50" onclick={back}>
        <svg viewBox="0 0 10 16" aria-hidden="true" class="h-3.5 fill-none stroke-ink" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2 2 8l6 6" /></svg>
        back
      </button>
    {/if}
    {#if project}
      <Menu label={unread ? `more, alerts: ${unread} unread` : 'more'} class="relative -mr-3 ml-auto grid size-9.5 flex-none place-content-center rounded-full hover:bg-page/50">
        {#snippet button()}
          <svg viewBox="0 0 4 18" aria-hidden="true" class="h-4.5 fill-ink"><path d="M2 0a2 2 0 1 0 0 4 2 2 0 0 0 0-4m0 7a2 2 0 1 0 0 4 2 2 0 0 0 0-4m0 7a2 2 0 1 0 0 4 2 2 0 0 0 0-4" /></svg>
          {#if unread}
            <span class="absolute -top-1 -right-1 grid h-5 min-w-5 place-content-center rounded-full bg-ink px-1 text-xs leading-none text-inside">{unread}</span>
          {/if}
        {/snippet}
        {#snippet items(close)}
          <button class="menu-item flex items-center justify-between gap-4" onclick={() => (close(), ask('alerts'))}>
            alerts
            {#if unread}
              <span class="grid h-6 min-w-6 place-content-center rounded-full bg-ink px-1.5 text-sm leading-none text-inside">{unread}</span>
            {/if}
          </button>
          <button class="menu-item" onclick={() => (close(), ask('settings'))}>settings</button>
          <button class="menu-item" onclick={() => (close(), change({ hidden: true }))}>hide</button>
        {/snippet}
      </Menu>
    {/if}
  </div>
  <h2 tabindex="-1" class="min-w-0 text-[28px] leading-tight font-semibold wrap-anywhere outline-none">{name}</h2>

  {#if project}
    <dl class="mt-3 flex flex-wrap gap-x-10 gap-y-3 empty:hidden">
      {#each stats(project, now, memKnown) as { label, value, normal, bad } (label)}
        <div>
          <dt class="text-soft">{label}</dt>
          <dd class="flex items-center gap-2 text-2xl leading-tight font-semibold">
            {#if normal}
              <span class="font-medium text-soft"><span class="sr-only">normal </span>{normal}</span>
              <svg viewBox="0 0 20 14" aria-hidden="true" class="w-5 fill-none stroke-soft" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2 7h16M13 2l5 5-5 5" /></svg>
              <span class="sr-only">now</span>
            {/if}
            <span class={bad ? 'text-bad' : ''}>{value}</span>
          </dd>
        </div>
      {/each}
      {#if untimed}
        <div>
          <dt class="text-soft">response</dt>
          <dd><button class="link text-lg" onclick={askForUrl}>add url</button></dd>
        </div>
      {/if}
    </dl>
    {#each facts(project) as fact (fact)}<p class="mt-2 font-medium">{fact}</p>{/each}
    {#if fell}
      <button class="button button-main mt-3 self-start" onclick={() => attempt(api.dismiss(of))}>got it</button>
    {/if}

    <ul aria-label="containers" class="mt-5 grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-4 gap-y-2">
      {#each containers as container (container.id)}
        <li class="contents">
          <span class="max-w-40 truncate" title={container.name}>{short(container.name, of)}</span>
          {#if container.state === 'running'}
            <span
              class={['h-3 rounded-[4px]', memKnown && 'min-w-0.75']}
              style:width="{(container.mem / most) * 100}%"
              style:background="var(--color-jelly-{project.color % 5})"
            ></span>
            <span class="text-right">{memKnown ? `${bytes(container.mem)}, ` : ''}cpu {Math.round(container.cpu)}%</span>
          {:else}
            <span class="col-span-2 text-soft">{stateOf(container)}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="mt-1">gone. its alerts are kept for 14 days.</p>
  {/if}

  <div class={['mt-6 flex flex-col', (project || chosen) && 'wide:min-h-64 wide:flex-1']}>
    {#if project || chosen}
      {#key jumps}
        <Logs {of} marker={chosen ? markOf(chosen) : markerNow} jump={chosen !== null} {saved} gone={!project} several={containers.length > 1} />
      {/key}
    {:else}
      {@render troubleList()}
    {/if}
  </div>
  </div>
</section>

{#if project && asked}
  <Dialog bind:this={dialog} title="{name} {asked}" onclose={() => (asked = null)}>
    {#if asked === 'alerts'}
      {@render troubleList()}
      {@render problem()}
    {:else}
      <form
        class="grid gap-5"
        onsubmit={(event) => {
          event.preventDefault()
          change(typed)
        }}
      >
        <label class="grid gap-1.5">
          <span class="font-medium">name</span>
          <input class="field" maxlength="80" value={typed.name ?? project.name} oninput={(event) => (typed.name = event.currentTarget.value)} />
        </label>
        <label class="grid gap-1.5">
          <span class="font-medium">url</span>
          <input
            bind:this={urlField}
            class="field"
            inputmode="url"
            autocapitalize="off"
            spellcheck="false"
            value={typed.url ?? project.speed.url ?? project.speed.guess ?? ''}
            oninput={(event) => (typed.url = event.currentTarget.value)}
          />
        </label>
        <fieldset>
          <legend class="mb-1.5 font-medium">colour</legend>
          <div class="flex gap-3">
            {#each [0, 1, 2, 3, 4] as color (color)}
              <input
                type="radio"
                name="colour"
                aria-label="colour {color + 1}"
                checked={(typed.color ?? project.color % 5) === color}
                onchange={() => (typed.color = color)}
                class="size-9 cursor-pointer appearance-none rounded-full checked:border-4 checked:border-ink"
                style:background="var(--color-jelly-{color})"
              />
            {/each}
          </div>
        </fieldset>
        <div class="flex flex-wrap items-center gap-2">
          <button class="button button-main">save</button>
          <button type="button" class="button" onclick={() => change({ name: null, url: null, color: null, hidden: null })}>reset</button>
        </div>
      </form>
      {@render problem()}
      <p role="status" class="mt-3 empty:mt-0">{said}</p>
    {/if}
  </Dialog>
{/if}
