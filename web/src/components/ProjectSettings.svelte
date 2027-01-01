<script lang="ts">
  import { api, type Change, type ProjectNow } from '../lib/api'
  import { answered } from '../lib/words'

  let { projectKey, project }: { projectKey: string; project: ProjectNow } = $props()

  let urlField: HTMLInputElement
  let edited = $state<{ name?: string; url?: string; color?: number }>({})
  let error = $state('')
  let status = $state('')
  let busy = $state(false)

  export const focusUrl = () => {
    if (project.speed.guess) edited.url ??= project.speed.guess
    urlField.focus()
  }

  async function change(changes: Change): Promise<boolean> {
    if (busy) return false
    busy = true
    error = ''
    // the server checks the url first, can take a few seconds
    status = 'saving'
    try {
      const { check } = await api.change(projectKey, changes)
      status = check ? answered(check) : 'saved.'
      return true
    } catch (failed) {
      status = ''
      error = (failed as Error).message
      return false
    } finally {
      busy = false
    }
  }

  function save(event: SubmitEvent) {
    event.preventDefault()
    change(edited)
  }

  async function reset() {
    if (await change({ name: null, url: null, color: null, hidden: null })) edited = {}
  }
</script>

<form class="grid gap-5" onsubmit={save}>
  <label class="grid gap-1.5">
    <span class="font-medium">name</span>
    <input class="field" maxlength="80" value={edited.name ?? project.name} oninput={(event) => (edited.name = event.currentTarget.value)} />
  </label>
  <label class="grid gap-1.5">
    <span class="font-medium">url</span>
    <input
      bind:this={urlField}
      class="field placeholder:text-soft"
      inputmode="url"
      autocapitalize="off"
      spellcheck="false"
      placeholder={project.speed.guess ?? ''}
      value={edited.url ?? project.speed.url ?? ''}
      oninput={(event) => (edited.url = event.currentTarget.value)}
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
          checked={(edited.color ?? project.color % 5) === color}
          onchange={() => (edited.color = color)}
          class="size-9 cursor-pointer appearance-none rounded-full checked:border-4 checked:border-ink"
          style:background="var(--color-jelly-{color})"
        />
      {/each}
    </div>
  </fieldset>
  <div class="flex flex-wrap items-center gap-2">
    <button class="button button-main disabled:opacity-60" disabled={busy}>save</button>
    <button type="button" class="button disabled:opacity-60" disabled={busy} onclick={reset}>reset</button>
  </div>
</form>
{#if error}<p role="alert" class="mt-4 font-semibold text-bad">{error}</p>{/if}
<p role="status" class="mt-3 empty:mt-0">{status}</p>
