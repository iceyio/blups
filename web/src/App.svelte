<script lang="ts">
  import Entry from './components/Entry.svelte'
  import Headline from './components/Headline.svelte'
  import Jar from './components/Jar.svelte'
  import { api, type Session } from './lib/api'
  import { live } from './lib/live.svelte'

  let session = $state<Session | null>(null)
  let unreachable = $state(false)
  let selected = $state<string | null>(null)

  async function check() {
    try {
      session = (await api.session()).state
      unreachable = false
    } catch {
      unreachable = true
      setTimeout(check, 3000)
    }
  }
  check()

  $effect(() => {
    if (session === 'ok') return live.start(check)
  })
</script>

{#if unreachable || !live.connected}
  <p role="status" class="fixed inset-x-0 top-0 z-10 bg-mark px-4 py-1.5 text-center font-medium text-mark-ink">
    lost touch with the server, trying again
  </p>
{/if}

{#if session === 'ok'}
  {#if live.snapshot}
    <main
      class="mx-auto grid max-w-340 gap-x-12 gap-y-5 px-4 py-4.5 wide:h-dvh wide:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)] wide:grid-rows-[auto_minmax(0,1fr)] wide:px-11 wide:pt-6.5 wide:pb-7.5"
    >
      <div class="wide:col-start-2"><Headline text={live.snapshot.headline} host={live.snapshot.host} /></div>
      <div class="grid h-117.5 wide:col-start-1 wide:row-span-2 wide:row-start-1 wide:h-auto">
        <Jar snapshot={live.snapshot} {selected} onboop={(key) => (selected = key)} onlittle={() => {}} />
      </div>
    </main>
  {/if}
{:else if session}
  <Entry setup={session === 'setup'} onopen={() => (session = 'ok')} />
{/if}
