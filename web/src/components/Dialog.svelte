<script lang="ts">
  import type { Snippet } from 'svelte'

  let { title, onclose, children }: { title: string; onclose: () => void; children: Snippet } = $props()

  const id = $props.id()
  let dialog: HTMLDialogElement
  export const close = () => dialog.close()
</script>

<dialog
  bind:this={dialog}
  {@attach (node) => node.showModal()}
  {onclose}
  closedby="any"
  aria-labelledby={id}
  class="m-auto max-h-[calc(100dvh-2rem)] w-[min(34rem,calc(100vw-2rem))] flex-col rounded-3xl bg-inside py-3 text-ink backdrop:bg-shade/45 open:flex wide:py-4"
>
  <!-- scroll in here so the scrollbar doesn't cut into the round corners -->
  <div class="min-h-0 overflow-auto overscroll-contain px-4.5 py-2 wide:px-7">
  <div class="mb-4 flex items-start justify-between gap-4">
    <h2 {id} class="min-w-0 text-2xl leading-tight font-semibold wrap-anywhere">{title}</h2>
    <button class="button" onclick={close}>close</button>
  </div>
  {@render children()}
  </div>
</dialog>
