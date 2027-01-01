<script lang="ts">
  import { tick, untrack } from 'svelte'
  import { api, type ContainerNow, type Incident, type LogLine, type ProjectNow } from '../lib/api'
  import { bytes } from '../lib/format'
  import { type Alert, toasts } from '../lib/toasts.svelte'
  import { facts, mark, short, stats } from '../lib/words'
  import AlertList from './AlertList.svelte'
  import Dialog from './Dialog.svelte'
  import Logs from './Logs.svelte'
  import Menu from './Menu.svelte'
  import ProjectSettings from './ProjectSettings.svelte'

  type Props = {
    projectKey: string
    name: string
    // `null` once it's removed
    project: ProjectNow | null
    now: number
    memKnown: boolean
    onhide?: () => void
    onclose?: () => void
  }
  let { projectKey, name, project, now, memKnown, onhide, onclose }: Props = $props()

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

  let openDialog = $state<'alerts' | 'settings' | null>(null)
  let dialog = $state<Dialog>()

  let settings = $state<ProjectSettings>()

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
    known = api.incidents(projectKey)
    known.then(
      (found) => ((incidents = found), (listed = 'yes')),
      (failed) => ((listed = 'failed'), fail(failed)),
    )
  }

  // dialogs cover the toasts, so show the error inside
  function fail({ message }: Error) {
    if (project && openDialog) error = message
    else toasts.add(message)
  }

  async function attempt<T>(work: Promise<T>): Promise<T | undefined> {
    error = ''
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
    incidents = incidents.map((other) => (other.id === incident.id ? { ...other, read: true } : other))
    attempt(api.read(incident.id))
  }

  // called from a toast
  export async function open({ kind, container }: Alert) {
    // the first load may not have it yet
    await known.catch(() => {})
    const found = await attempt(api.incidents(projectKey))
    if (!found) return
    incidents = found
    listed = 'yes'
    const incident = found.find((incident) => incident.kind === kind && (container === null || incident.container === container))
    if (incident) goTo(incident)
  }

  // docker deletes logs with the container, so use the saved ones
  async function savedLines(found: LogLine[]): Promise<LogLine[]> {
    const incident = chosen ?? (await known.catch(() => [])).find(({ start }) => start === marker)
    if (!incident) return []
    const { at } = markOf(incident)
    if (!chosen && found.length && found[0].at > at) return []
    const { id, container } = incident
    // no container to compare, so check for lines near the alert
    const has = (line: LogLine) => (container === null ? line.at >= at - AROUND : line.container === container)
    if (found.some((line) => line.at <= at && has(line))) return []
    return (await attempt(api.incident(id)))?.lines ?? []
  }

  // removed projects go back to their alert list first
  const back = () => (project || !chosen ? onclose?.() : (chosen = null))

  function show(dialog: typeof openDialog) {
    error = ''
    openDialog = dialog
  }

  function retry() {
    listed = 'loading'
    error = ''
    load()
  }

  async function hide() {
    if (await attempt(api.change(projectKey, { hidden: true }))) onhide?.()
  }

  async function addUrl() {
    show('settings')
    await tick()
    settings?.focusUrl()
  }

  function stateOf({ state, exitCode }: ContainerNow): string {
    if (state !== 'exited' && state !== 'dead') return state
    return exitCode ? `exited with code ${exitCode}` : 'finished'
  }
</script>

{#snippet alertList()}
  <AlertList {incidents} {listed} {now} current={chosen} onselect={goTo} onretry={retry} />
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
          <button class="menu-item flex items-center justify-between gap-4" onclick={() => (close(), show('alerts'))}>
            alerts
            {#if unread}
              <span class="grid h-6 min-w-6 place-content-center rounded-full bg-ink px-1.5 text-sm leading-none text-inside">{unread}</span>
            {/if}
          </button>
          <button class="menu-item" onclick={() => (close(), show('settings'))}>settings</button>
          <button class="menu-item" onclick={() => (close(), hide())}>hide</button>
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
          <dd><button class="link text-lg" onclick={addUrl}>add url</button></dd>
        </div>
      {/if}
    </dl>
    {#each facts(project) as fact (fact)}<p class="mt-2 font-medium">{fact}</p>{/each}
    {#if fell}
      <button class="button button-main mt-3 self-start" onclick={() => attempt(api.dismiss(projectKey))}>got it</button>
    {/if}

    <ul aria-label="containers" class="mt-5 grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-4 gap-y-2">
      {#each containers as container (container.id)}
        <li class="contents">
          <span class="max-w-40 truncate" title={container.name}>{short(container.name, projectKey)}</span>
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
        <Logs
          {projectKey}
          marker={chosen ? markOf(chosen) : markerNow}
          jump={chosen !== null}
          {savedLines}
          gone={!project}
          several={containers.length > 1}
          onlatest={() => {
            if (project) chosen = null
          }}
        />
      {/key}
    {:else}
      {@render alertList()}
    {/if}
  </div>
  </div>
</section>

{#if project && openDialog}
  <Dialog bind:this={dialog} title="{name} {openDialog}" onclose={() => (openDialog = null)}>
    {#if openDialog === 'alerts'}
      {@render alertList()}
      {@render problem()}
    {:else}
      <ProjectSettings bind:this={settings} {projectKey} {project} />
      {@render problem()}
    {/if}
  </Dialog>
{/if}
