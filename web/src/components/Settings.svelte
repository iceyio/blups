<script lang="ts">
  import { api } from '../lib/api'
  import { type Name, theme, THEMES } from '../lib/theme.svelte'
  import Dialog from './Dialog.svelte'
  import Notifications from './Notifications.svelte'

  let { onclose }: { onclose: () => void } = $props()

  let current = $state('')
  let password = $state('')
  let error = $state('')
  let said = $state('')
  let busy = $state(false)

  async function change(event: SubmitEvent) {
    event.preventDefault()
    busy = true
    error = said = ''
    try {
      await api.password(current, password)
      current = password = ''
      said = 'password changed. other devices are signed out.'
    } catch (failed) {
      error = (failed as Error).message
    } finally {
      busy = false
    }
  }
</script>

<Dialog title="settings" {onclose}>
  <fieldset>
    <legend class="mb-2 font-medium">theme</legend>
    <div class="flex flex-wrap gap-x-6 gap-y-3">
      {#each Object.entries(THEMES) as [name, color] (name)}
        <label class="flex cursor-pointer items-center gap-2">
          <input
            type="radio"
            name="theme"
            checked={theme.name === name}
            onchange={() => theme.choose(name as Name)}
            class="size-9 cursor-pointer appearance-none rounded-full border-2 border-soft checked:border-4 checked:border-ink"
            style:background={color}
          />
          {name}
        </label>
      {/each}
    </div>
  </fieldset>
  <Notifications />
  <form class="mt-7 grid gap-4" onsubmit={change}>
    <!-- password managers want a username -->
    <input type="text" autocomplete="username" value="blups" hidden readonly />
    <label class="grid gap-1.5">
      <span class="font-medium">current password</span>
      <input class="field" type="password" autocomplete="current-password" required bind:value={current} />
    </label>
    <label class="grid gap-1.5">
      <span class="font-medium">new password</span>
      <input class="field" type="password" autocomplete="new-password" required aria-describedby="new-hint" bind:value={password} />
    </label>
    <p id="new-hint" class="-mt-2 text-soft">10 characters or more.</p>
    <button class="button button-main justify-self-start disabled:opacity-60" disabled={busy}>change password</button>
  </form>
  {#if error}<p role="alert" class="mt-4 font-semibold text-bad">{error}</p>{/if}
  <p role="status" class="mt-3 empty:mt-0">{said}</p>
</Dialog>
