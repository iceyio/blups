<script lang="ts">
  import { tick, untrack } from 'svelte'
  import Elsewhere from './components/Elsewhere.svelte'
  import Entry from './components/Entry.svelte'
  import Headline from './components/Headline.svelte'
  import Jar from './components/Jar.svelte'
  import Panel from './components/Panel.svelte'
  import ProjectList from './components/ProjectList.svelte'
  import Settings from './components/Settings.svelte'
  import Toasts from './components/Toasts.svelte'
  import { api, type Elsewhere as Other, type Session, type Snapshot } from './lib/api'
  import { live } from './lib/live.svelte'
  import { type Alert, begun, toasts } from './lib/toasts.svelte'
  import { news } from './lib/words'

  let session = $state<Session | null>(null)
  let unreachable = $state(false)
  let elsewhere = $state.raw<Other[]>([])
  let selected = $state(fromAddress())
  let settings = $state(false)
  let list = $state<ProjectList>()
  let panel = $state<HTMLElement>()
  let view = $state<Panel>()

  const snapshot = $derived(live.snapshot)
  const project = $derived(snapshot?.projects.find(({ key }) => key === selected) ?? null)
  const gone = $derived(elsewhere.find(({ key, gone }) => gone && key === selected) ?? null)

  let retry: ReturnType<typeof setTimeout> | undefined
  let closed = false

  async function check() {
    clearTimeout(retry)
    retry = undefined
    try {
      session = (await api.session()).state
      unreachable = false
    } catch {
      unreachable = true
      if (!closed) retry = setTimeout(check, 3000)
    }
  }
  check()

  $effect(() => () => {
    closed = true
    clearTimeout(retry)
  })

  function enter() {
    selected = null
    history.replaceState(null, '', location.pathname)
    session = 'ok'
  }

  async function leave() {
    try {
      await api.logout()
      session = 'login'
    } catch (failed) {
      toasts.add((failed as Error).message)
      check()
    }
  }

  // someone may have set a password in the meantime
  const recheck = () => session === 'setup' && check()

  $effect(() => {
    if (session !== 'ok') return
    const stop = live.start(check)
    return () => {
      stop()
      toasts.clear()
    }
  })

  // don't notify for alerts that were already there
  let before: Snapshot | null = null
  $effect(() => {
    if (before && snapshot) for (const alert of begun(before, snapshot)) untrack(() => toasts.add(news(alert), alert))
    before = snapshot
  })

  const lookElsewhere = () => api.elsewhere().then((found) => (elsewhere = found), () => {})
  const keys = $derived(snapshot && JSON.stringify(snapshot.projects.map(({ key }) => key).sort()))
  $effect(() => {
    if (keys) lookElsewhere()
  })

  function fromAddress(): string | null {
    try {
      return decodeURIComponent(location.hash.slice(1)) || null
    } catch {
      return null
    }
  }

  async function choose(key: string | null) {
    if (key === selected) return
    selected = key
    history.pushState(null, '', key === null ? location.pathname : `#${encodeURIComponent(key)}`)
    await tick()
    // the clicked row is gone, so move the focus
    if (document.activeElement === document.body) panel?.querySelector('h2')?.focus({ preventScroll: true })
    if (panel && matchMedia('(max-width: 859.98px)').matches) {
      const still = matchMedia('(prefers-reduced-motion: reduce)').matches
      panel.scrollIntoView({ behavior: still ? 'auto' : 'smooth', block: 'start' })
    }
  }

  async function openAlert(alert: Alert) {
    await choose(alert.project.key)
    await view?.open(alert)
  }

  // a text selection can end outside the panel, that's not a click on the background
  let away = false
  const onNothing = ({ target }: Event) => !(target as Element).closest?.('[data-keeps], a, button, dialog, [popover]')
  function press(event: PointerEvent) {
    // jellies prevent the event. with a menu open, a click only closes it
    const menuOpen = [...document.querySelectorAll<HTMLElement>('[popover]')].some((menu) => menu.matches(':popover-open'))
    away = !event.defaultPrevented && !menuOpen && onNothing(event)
  }
  const click = (event: MouseEvent) => away && onNothing(event) && choose(null)

  async function back() {
    const was = selected
    await choose(null)
    if (was !== null) list?.show([was])
  }

  async function showLittle(keys: string[]) {
    if (selected !== null) await choose(null)
    list?.show(keys)
  }

  async function unhide(key: string) {
    await api.change(key, { hidden: false }).catch((failed: Error) => toasts.add(failed.message))
    lookElsewhere()
  }
</script>

<!-- back/forward and typed urls -->
<svelte:window onpopstate={() => (selected = fromAddress())} onfocus={recheck} onpointerdown={press} onclick={click} />

{#if unreachable || !live.connected}
  <p role="status" class="fixed inset-x-0 top-0 z-10 bg-mark px-4 py-1.5 text-center font-medium text-mark-ink">
    lost touch with the server, trying again
  </p>
{/if}

{#if session === 'ok'}
  {#if snapshot}
    <main
      class="mx-auto grid max-w-400 grid-cols-[minmax(0,1fr)] gap-x-14 gap-y-5 px-4 py-4.5 wide:h-dvh wide:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)] wide:grid-rows-[auto_minmax(0,1fr)] wide:gap-y-0 wide:px-11 wide:pt-6.5 wide:pb-7.5"
    >
      <div class="wide:col-start-2">
        <Headline text={snapshot.headline} host={snapshot.host} now={snapshot.at} diskLow={snapshot.diskLow} onsettings={() => (settings = true)} onlogout={leave} />
        {#if !snapshot.dockerOk}
          <p class="mb-3">can't reach docker. is it running, and may blups use its socket? it keeps trying.</p>
        {:else if !snapshot.memKnown}
          <p class="mb-3">
            docker has no memory numbers, because memory accounting is off on this machine.
            <a class="link" href="https://docs.docker.com/engine/containers/runmetrics/" target="_blank" rel="noreferrer">how to turn it on</a>
          </p>
        {/if}
        {#if snapshot.diskLow}
          <p class="mb-3 font-semibold text-bad">low disk space. {Math.round(snapshot.host.diskPct)}% used.</p>
        {/if}
      </div>
      <div class="grid h-117.5 wide:col-start-1 wide:row-span-2 wide:row-start-1 wide:h-auto">
        <Jar {snapshot} {selected} onboop={choose} onlittle={showLittle} />
      </div>
      {#if selected !== null && (project || gone)}
        <div bind:this={panel} data-keeps class="scroll-mt-4 wide:col-start-2 wide:min-h-0">
          {#key selected}
            <Panel
              bind:this={view}
              projectKey={selected}
              name={project?.name ?? gone!.name}
              {project}
              now={snapshot.at}
              memKnown={snapshot.memKnown}
              onhide={() => choose(null)}
              onclose={back}
            />
          {/key}
        </div>
      {:else}
        <!-- room for focus rings -->
        <div class="relative wide:col-start-2 wide:-mx-1 wide:min-h-0 wide:overflow-auto wide:p-1">
          <ProjectList bind:this={list} {snapshot} history={live.history} onchoose={choose} />
          <Elsewhere all={elsewhere} onopen={choose} onunhide={unhide} />
        </div>
      {/if}
    </main>
    <Toasts onopen={openAlert} />
    {#if settings}<Settings onclose={() => (settings = false)} />{/if}
  {/if}
{:else if session}
  <Entry setup={session === 'setup'} onopen={enter} onrefused={recheck} />
{/if}
