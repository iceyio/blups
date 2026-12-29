<script lang="ts">
  import { type Alert, toasts } from '../lib/toasts.svelte'

  let { onopen }: { onopen: (alert: Alert) => void } = $props()

  let hovered = $state(false)
  let focused = $state(false)
  const any = $derived(toasts.all.length > 0)

  $effect(() => {
    if (!any) {
      // removed elements don't fire leave or blur
      hovered = focused = false
      return
    }
    // don't time out while hidden, hovered or focused
    const timer = setInterval(() => document.hidden || hovered || focused || toasts.age(), 1000)
    return () => clearInterval(timer)
  })
</script>

{#if any}
  <section
    aria-label="notifications"
    data-keeps
    class="pointer-events-none fixed inset-x-4 bottom-4 z-20 grid justify-items-end gap-2.5 wide:right-6 wide:bottom-6 wide:left-auto"
    onpointerover={(event) => (hovered = event.pointerType !== 'touch')}
    onpointerleave={() => (hovered = false)}
    onfocusin={() => (focused = true)}
    onfocusout={() => (focused = false)}
  >
    {#each toasts.all as { id, text, alert } (id)}
      <!-- no role here, the hidden headline already announces alerts -->
      <div
        class="pointer-events-auto flex w-full items-center rounded-2xl border-2 border-ink bg-inside transition duration-200 motion-safe:starting:translate-y-4 motion-safe:starting:opacity-0 wide:w-88"
      >
        {#if alert}
          <button
            class="flex min-w-0 flex-1 items-center gap-3 rounded-2xl py-2.5 pl-4 text-left"
            onclick={() => {
              toasts.drop(id)
              onopen(alert)
            }}
          >
            <i class="h-4.5 w-5 flex-none rounded-[50%_50%_46%_46%/58%_58%_42%_42%]" style:background="var(--color-jelly-{alert.project.color % 5})"></i>
            <span class="min-w-0">
              <b class="block truncate font-semibold">{alert.project.name}</b>
              {text}
            </span>
          </button>
        {:else}
          <p role="alert" class="min-w-0 flex-1 py-3 pl-4 font-semibold wrap-anywhere text-bad">{text}</p>
        {/if}
        <button aria-label="dismiss" class="mx-1.5 grid size-9.5 flex-none place-content-center rounded-full hover:bg-page/50" onclick={() => toasts.drop(id)}>
          <svg viewBox="0 0 12 12" aria-hidden="true" class="size-3 fill-none stroke-ink" stroke-width="2.4" stroke-linecap="round"><path d="M1.5 1.5l9 9M10.5 1.5l-9 9" /></svg>
        </button>
      </div>
    {/each}
  </section>
{/if}
