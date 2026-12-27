<script lang="ts">
  import Entry from './components/Entry.svelte'
  import { api, type Session } from './lib/api'
  import { live } from './lib/live.svelte'

  let session = $state<Session | null>(null)
  let unreachable = $state(false)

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
  <main class="p-8">
    <h1 class="text-4xl font-semibold">{live.snapshot?.headline}</h1>
  </main>
{:else if session}
  <Entry setup={session === 'setup'} onopen={() => (session = 'ok')} />
{/if}
