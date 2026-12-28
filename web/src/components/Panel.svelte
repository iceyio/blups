<script lang="ts">
  import { tick, untrack } from 'svelte'
  import { api, type Change, type ContainerNow, type Incident, type ProjectNow } from '../lib/api'
  import { bytes } from '../lib/format'
  import { answered, facts, mark, short, trouble } from '../lib/words'
  import Logs from './Logs.svelte'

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

  let incidents = $state.raw<Incident[]>([])
  // shows its saved logs instead of the live ones
  let opened = $state.raw<Incident | null>(null)
  let nothingInDocker = $state(false)
  let error = $state('')
  let said = $state('')

  const VIEWS = ['logs', 'trouble', 'settings'] as const
  type View = (typeof VIEWS)[number]
  let view = $state<View>('logs')
  // removed projects only have their alerts
  const shown = $derived<View>(project ? view : opened ? 'logs' : 'trouble')
  let tabs = $state<HTMLElement>()

  let urlField = $state<HTMLInputElement>()
  // unsaved form changes
  let typedName = $state<string | null>(null)
  let typedUrl = $state<string | null>(null)

  // lines from the same ms as the crash go before it
  const markOf = (incident: Incident) => ({ at: incident.start + (incident.kind === 'crash' ? 1 : 0), text: mark(incident, now) })

  const fell = $derived(project?.problems.some((problem) => problem.kind === 'fellOver') ?? false)
  const untimed = $derived(project?.presence === 'running' && ['noUrl', 'unproven'].includes(project.speed.state))
  const marker = $derived(project?.marker ?? null)
  const current = $derived(incidents.find((incident) => incident.start === marker) ?? null)
  const markerNow = $derived(marker === null ? null : current ? markOf(current) : { at: marker, text: 'this is where it began' })
  const most = $derived(Math.max(1, ...(project?.containers ?? []).map((container) => container.mem)))
  const containers = $derived((project?.containers ?? []).toSorted((a, b) => b.mem - a.mem))

  // reload the incidents when this changes
  const troubles = $derived(JSON.stringify([marker, project?.problems.map((problem) => problem.kind)]))
  $effect(() => {
    void troubles
    api.incidents(of).then(
      (found) => (incidents = found),
      (failed: Error) => (error = failed.message),
    )
  })

  // docker deletes logs with the container, so use the saved ones
  $effect(() => {
    if (nothingInDocker && current) {
      const { id } = current
      untrack(() => open(id))
    }
  })

  async function attempt<T>(work: Promise<T>): Promise<T | undefined> {
    error = said = ''
    try {
      return await work
    } catch (failed) {
      error = (failed as Error).message
    }
  }

  async function open(id: number) {
    opened = (await attempt(api.incident(id))) ?? opened
  }

  async function openSaved(id: number) {
    await open(id)
    if (opened?.id === id) view = 'logs'
  }

  async function turn(event: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key]
    if (!step) return
    event.preventDefault()
    view = VIEWS[(VIEWS.indexOf(view) + step + VIEWS.length) % VIEWS.length]
    await tick()
    tabs?.querySelector<HTMLElement>('[aria-selected=true]')?.focus()
  }

  async function change(what: Change) {
    const done = await attempt(api.change(of, what))
    if (!done) return
    said = done.check ? answered(done.check) : 'saved.'
    if (what.name === null) typedName = null
    if (what.url === null) typedUrl = null
    if (what.hidden) onhide?.()
  }

  async function askForUrl() {
    view = 'settings'
    await tick()
    urlField?.focus()
  }

  function stateOf({ state, exitCode }: ContainerNow): string {
    if (state !== 'exited' && state !== 'dead') return state
    return exitCode ? `exited with code ${exitCode}` : 'finished'
  }

  const field = 'w-full rounded-xl border-2 border-rim bg-inside px-3 py-1.5'
</script>

{#snippet actions(what: string)}
  <div class="flex gap-2">
    <button class="button">save</button>
    <button type="button" class="button" aria-label="reset {what}" onclick={() => change({ [what]: null })}>reset</button>
  </div>
{/snippet}

<section aria-label={name} class="flex flex-col rounded-3xl bg-inside px-4.5 py-5 wide:h-full wide:overflow-auto wide:px-7 wide:py-6">
  <div class="flex items-start justify-between gap-4">
    <h2 tabindex="-1" class="min-w-0 text-[28px] leading-tight font-semibold wrap-anywhere outline-none">{name}</h2>
    {#if onclose}<button class="button" onclick={onclose}>all projects</button>{/if}
  </div>

  {#if project}
    <p class="mt-1">
      {facts(project, now, memKnown)}
      {#if untimed}<button class="link" onclick={askForUrl}>add a url to time it</button>{/if}
    </p>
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

    <div bind:this={tabs} role="tablist" aria-label="about {name}" class="mt-6 flex gap-1 border-b-2 border-ink">
      {#each VIEWS as one (one)}
        <button
          role="tab"
          id="tab-{one}"
          aria-selected={view === one}
          aria-controls="view"
          tabindex={view === one ? 0 : -1}
          onclick={() => (view = one)}
          onkeydown={turn}
          class="rounded-t-xl px-4 py-2 font-medium hover:bg-page/50 aria-selected:bg-ink aria-selected:text-inside"
        >
          {one}{#if one === 'trouble' && incidents.length}{' '}{incidents.length}{/if}
        </button>
      {/each}
    </div>
  {:else}
    <p class="mt-1">gone. its trouble is kept for 14 days.</p>
  {/if}

  {#if error}<p role="alert" class="mt-4 font-semibold text-bad">{error}</p>{/if}

  <div
    id="view"
    role={project ? 'tabpanel' : undefined}
    aria-labelledby={project ? `tab-${view}` : undefined}
    class={['mt-5 flex flex-col', shown === 'logs' && 'wide:min-h-64 wide:flex-1']}
  >
    {#if shown === 'logs'}
      {#if opened}
        <div class="mb-4 flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
          <p>
            saved logs of {trouble(opened, now)}.
            {#if opened.before.length > 1}
              <span class="block">
                in the 10 minutes before, its ram went from {bytes(opened.before[0].mem)} to {bytes(opened.before.at(-1)!.mem)}.
              </span>
            {/if}
          </p>
          <button class="button" onclick={() => (opened = null)}>{project ? 'back to the logs of now' : 'back to its trouble'}</button>
        </div>
        {#key opened.id}
          <Logs {of} saved={opened.lines} marker={markOf(opened)} />
        {/key}
      {:else}
        <Logs {of} marker={markerNow} onempty={() => (nothingInDocker = true)} />
      {/if}
    {:else if shown === 'trouble'}
      <ul class="-mx-3 grid">
        {#each incidents as incident (incident.id)}
          <li>
            <button
              class="flex w-full items-baseline justify-between gap-4 rounded-xl px-3 py-3 text-left hover:bg-page/50"
              aria-current={opened?.id === incident.id}
              onclick={() => openSaved(incident.id)}
            >
              {trouble(incident, now)}
              <span aria-hidden="true" class="link whitespace-nowrap">see logs</span>
            </button>
          </li>
        {:else}
          <li class="px-3 text-soft">no trouble so far.</li>
        {/each}
      </ul>
    {:else if project}
      <div class="grid max-w-xl gap-6">
        <form
          class="flex flex-wrap items-end gap-2"
          onsubmit={(event) => {
            event.preventDefault()
            change({ name: typedName ?? project.name })
          }}
        >
          <label class="grid min-w-48 flex-1 gap-1.5">
            <span class="font-medium">name</span>
            <input class={field} maxlength="80" value={typedName ?? project.name} oninput={(event) => (typedName = event.currentTarget.value)} />
          </label>
          {@render actions('name')}
        </form>
        <form
          class="flex flex-wrap items-end gap-2"
          onsubmit={(event) => {
            event.preventDefault()
            change({ url: urlField!.value })
          }}
        >
          <label class="grid min-w-48 flex-1 gap-1.5">
            <span class="font-medium">url</span>
            <input
              bind:this={urlField}
              class={field}
              inputmode="url"
              autocapitalize="off"
              spellcheck="false"
              value={typedUrl ?? project.speed.url ?? project.speed.guess ?? ''}
              oninput={(event) => (typedUrl = event.currentTarget.value)}
            />
          </label>
          {@render actions('url')}
        </form>
        <div class="flex flex-wrap items-end justify-between gap-2">
          <fieldset>
            <legend class="mb-1.5 font-medium">colour</legend>
            <div class="flex gap-3">
              {#each [0, 1, 2, 3, 4] as color (color)}
                <input
                  type="radio"
                  name="colour"
                  aria-label="colour {color + 1}"
                  checked={project.color % 5 === color}
                  onchange={() => change({ color })}
                  class="size-9 cursor-pointer appearance-none rounded-full checked:border-4 checked:border-ink"
                  style:background="var(--color-jelly-{color})"
                />
              {/each}
            </div>
          </fieldset>
          <button class="button" aria-label="reset colour" onclick={() => change({ color: null })}>reset</button>
        </div>
        <div class="flex flex-wrap items-center gap-2 border-t-2 border-page pt-5">
          <p class="mr-auto">take it out of the jar and the list</p>
          <div class="flex gap-2">
            <button class="button" onclick={() => change({ hidden: true })}>hide it</button>
            <button class="button" aria-label="reset hiding" onclick={() => change({ hidden: null })}>reset</button>
          </div>
        </div>
        <p role="status">{said}</p>
      </div>
    {/if}
  </div>
</section>
