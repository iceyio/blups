<script lang="ts">
  import { api } from '../lib/api'

  let { setup, onopen }: { setup: boolean; onopen: () => void } = $props()

  let code = $state('')
  let password = $state('')
  let error = $state('')
  let busy = $state(false)

  async function submit(event: SubmitEvent) {
    event.preventDefault()
    busy = true
    error = ''
    try {
      await (setup ? api.setup(code, password) : api.login(password))
      onopen()
    } catch (failed) {
      error = (failed as Error).message
    } finally {
      busy = false
    }
  }

  const field = 'w-full rounded-xl border-3 border-rim px-3 py-2 text-lg'
</script>

<main class="mx-auto flex min-h-dvh max-w-104 flex-col justify-center px-4 py-10">
  <div class="mx-auto h-7 w-3/4 rounded-t-[10px] rounded-b-sm bg-lid"></div>
  <div class="mx-auto h-4 w-[68%] border-x-4 border-rim bg-inside"></div>
  <form onsubmit={submit} class="grid gap-4 rounded-[46px] border-4 border-rim bg-inside px-8 pt-8 pb-9">
    <h1 class="text-3xl font-semibold">{setup ? 'hello, new jar' : 'blups'}</h1>
    {#if setup}
      <p>blups printed a code in its own log. it shows this jar is yours.</p>
      <label class="grid gap-1">
        code
        <input class="{field} uppercase" bind:value={code} required autocomplete="off" spellcheck="false" />
      </label>
    {/if}
    <!-- password managers want a username -->
    <input type="text" autocomplete="username" value="blups" hidden readonly />
    <label class="grid gap-1">
      password
      <input
        class={field}
        type="password"
        bind:value={password}
        required
        autocomplete={setup ? 'new-password' : 'current-password'}
        aria-describedby={setup ? 'password-hint' : undefined}
      />
    </label>
    {#if setup}<p id="password-hint" class="-mt-3 text-soft">10 characters or more.</p>{/if}
    {#if error}<p role="alert" class="font-semibold text-bad">{error}</p>{/if}
    <button disabled={busy} class="rounded-xl bg-ink px-4 py-2.5 text-lg font-semibold text-inside disabled:opacity-60">
      open the jar
    </button>
  </form>
</main>
