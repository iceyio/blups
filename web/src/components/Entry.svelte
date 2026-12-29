<script lang="ts">
  import { api } from '../lib/api'
  import { FACES } from '../lib/jar/draw'

  let { setup, onopen, onrefused }: { setup: boolean; onopen: () => void; onrefused: () => void } = $props()

  let password = $state('')
  let error = $state('')
  let busy = $state(false)
  let field: HTMLInputElement

  async function submit(event: SubmitEvent) {
    event.preventDefault()
    busy = true
    error = ''
    try {
      await (setup ? api.setup(password) : api.login(password))
      onopen()
    } catch (failed) {
      error = (failed as Error).message
      onrefused()
      field.select()
    } finally {
      busy = false
    }
  }
</script>

<!-- same jelly as the icon, cut off by the page -->
<main class="flex min-h-dvh flex-col items-center justify-center overflow-hidden px-4 pt-22 pb-14 text-on-jelly wide:pt-40">
  <div class="relative w-full max-w-74 wide:max-w-92">
    <svg
      viewBox="0 0 64 64"
      aria-hidden="true"
      class="pointer-events-none absolute -top-36 left-1/2 w-190 max-w-none -translate-x-1/2 overflow-visible wide:-top-50 wide:w-295"
    >
      <path d="M32 6c17 0 28 14 28 30C61 60 63 100 63 236H1C1 100 3 60 4 36C4 20 15 6 32 6z" class="fill-jelly-0" />
      <g class="fill-shine" opacity=".2"><circle cx="46" cy="22" r="7" /><circle cx="15" cy="44" r="6" /></g>
      <path d="M10.5 28Q14 16 24 11.5" class="fill-none stroke-shine" opacity=".62" stroke-width="2" stroke-linecap="round" />
    </svg>
    <!-- errors use the space below so the jelly doesn't jump -->
    <form onsubmit={submit} class={['relative grid gap-4', error && '-mb-12']}>
      <svg
        viewBox="0 0 60 32"
        aria-hidden="true"
        class="mx-auto w-37 fill-none stroke-on-jelly wide:w-55"
        stroke-width="3.6"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        {#if error}
          <path d={FACES.fellOver} />
        {:else}
          <path d={FACES.smile} />
          {#if password}
            <path d={FACES.sleepy} />
          {:else}
            <g class="fill-on-jelly stroke-none"><circle cx="13" cy="11" r="4.6" /><circle cx="47" cy="11" r="4.6" /></g>
          {/if}
        {/if}
      </svg>
      <h1 class="text-center text-[44px] leading-none font-semibold wide:mb-2 wide:text-[56px]">blups</h1>
      {#if setup}<p class="text-center text-lg">choose a password.</p>{/if}
      <!-- password managers want a username -->
      <input type="text" autocomplete="username" value="blups" hidden readonly />
      <label class="grid gap-1">
        password
        <input
          class="h-13 w-full rounded-xl border-3 border-on-jelly bg-inside px-3 text-lg text-ink"
          type="password"
          bind:this={field}
          bind:value={password}
          {@attach (node) => node.focus()}
          required
          autocomplete={setup ? 'new-password' : 'current-password'}
          aria-describedby={setup ? 'password-hint' : undefined}
          oninput={() => (error = '')}
        />
      </label>
      {#if setup}<p id="password-hint" class="-mt-2">10 characters or more.</p>{/if}
      {#if error}<p role="alert" class="justify-self-start rounded-lg bg-inside px-3 py-1 font-semibold text-bad">{error}</p>{/if}
      <button disabled={busy} class="h-13 rounded-xl bg-on-jelly px-4 text-lg font-semibold text-shine disabled:opacity-60">{setup ? 'set password' : 'sign in'}</button>
    </form>
  </div>
</main>
