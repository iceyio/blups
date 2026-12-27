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

  let settings = $state(false)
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

  async function change(what: Change) {
    const done = await attempt(api.change(of, what))
    if (!done) return
    said = done.check ? answered(done.check) : 'saved.'
    if (what.name === null) typedName = null
    if (what.url === null) typedUrl = null
    if (what.hidden) onhide?.()
  }

  async function askForUrl() {
    settings = true
    await tick()
    urlField?.focus()
  }

  function stateOf({ state, exitCode }: ContainerNow): string {
    if (state !== 'exited' && state !== 'dead') return state
    return exitCode ? `exited with code ${exitCode}` : 'finished'
  }

  const field = 'min-w-0 flex-1 rounded-lg border-2 border-rim bg-inside px-2 py-0.5'
</script>

<section aria-label={name} class="relative rounded-[18px] bg-inside px-4.5 py-4 wide:max-h-full wide:overflow-auto">
  <div class="flex items-baseline justify-between gap-4">
    <h2 class="min-w-0 text-[21px] font-semibold wrap-anywhere">{name}</h2>
    {#if onclose}<button class="link" onclick={onclose}>close</button>{/if}
  </div>

  {#if project}
    <p>
      {facts(project, now, memKnown)}
      {#if untimed}<button class="link" onclick={askForUrl}>add a url to time it</button>{/if}
      {#if fell}<button class="link" onclick={() => attempt(api.dismiss(of))}>got it</button>{/if}
    </p>

    <ul aria-label="containers" class="mt-2 mb-3 grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-3 gap-y-0.75">
      {#each containers as container (container.id)}
        <li class="contents">
          <span class="max-w-40 truncate" title={container.name}>{short(container.name, of)}</span>
          {#if container.state === 'running'}
            <span
              class={['h-2.75 rounded-[3px]', memKnown && 'min-w-0.75']}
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
    <p class="mb-3">gone. its trouble is kept for 14 days.</p>
  {/if}

  {#if error}<p role="alert" class="mb-2 font-semibold text-bad">{error}</p>{/if}

  {#if opened}
    <p class="mb-1">
      saved logs of {trouble(opened, now)}.
      {#if project}<button class="link" onclick={() => (opened = null)}>back to the logs of now</button>{/if}
    </p>
    {#if opened.before.length > 1}
      <p class="mb-2">
        in the 10 minutes before, its ram went from {bytes(opened.before[0].mem)} to {bytes(opened.before.at(-1)!.mem)}.
      </p>
    {/if}
    {#key opened.id}
      <Logs {of} saved={opened.lines} marker={markOf(opened)} />
    {/key}
  {:else if project}
    <Logs {of} marker={markerNow} onempty={() => (nothingInDocker = true)} />
  {/if}

  {#if incidents.length}
    <h3 class="mt-4 font-semibold">earlier trouble</h3>
    <ul>
      {#each incidents as incident (incident.id)}
        <li>
          <button class="link text-left" aria-current={opened?.id === incident.id} onclick={() => open(incident.id)}>
            {trouble(incident, now)}
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  {#if project}
    <details bind:open={settings} class="mt-4">
      <summary class="cursor-pointer font-semibold">settings</summary>
      <div class="mt-2 grid gap-2.5">
        <form
          class="flex flex-wrap items-center gap-2"
          onsubmit={(event) => {
            event.preventDefault()
            change({ name: typedName ?? project.name })
          }}
        >
          <label class="flex min-w-48 flex-1 items-center gap-2">
            <span class="w-14">name</span>
            <input class={field} maxlength="80" value={typedName ?? project.name} oninput={(event) => (typedName = event.currentTarget.value)} />
          </label>
          <button class="link">save</button>
          <button type="button" class="link" aria-label="reset name" onclick={() => change({ name: null })}>reset</button>
        </form>
        <form
          class="flex flex-wrap items-center gap-2"
          onsubmit={(event) => {
            event.preventDefault()
            change({ url: urlField!.value })
          }}
        >
          <label class="flex min-w-48 flex-1 items-center gap-2">
            <span class="w-14">url</span>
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
          <button class="link">save</button>
          <button type="button" class="link" aria-label="reset url" onclick={() => change({ url: null })}>reset</button>
        </form>
        <div class="flex flex-wrap items-center gap-2">
          <fieldset class="flex items-center gap-2">
            <legend class="float-left mr-2 w-14">colour</legend>
            {#each [0, 1, 2, 3, 4] as color (color)}
              <input
                type="radio"
                name="colour"
                aria-label="colour {color + 1}"
                checked={project.color % 5 === color}
                onchange={() => change({ color })}
                class="size-7 cursor-pointer appearance-none rounded-full checked:border-4 checked:border-ink"
                style:background="var(--color-jelly-{color})"
              />
            {/each}
          </fieldset>
          <button class="link" aria-label="reset colour" onclick={() => change({ color: null })}>reset</button>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <button class="link" onclick={() => change({ hidden: true })}>hide it</button>
          <button class="link" aria-label="reset hiding" onclick={() => change({ hidden: null })}>reset</button>
        </div>
        <p role="status">{said}</p>
      </div>
    </details>
  {/if}
</section>
