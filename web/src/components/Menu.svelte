<script lang="ts">
  import type { Snippet } from 'svelte'

  type Props = {
    label: string
    class: string
    button: Snippet
    items: Snippet<[close: () => void]>
  }
  let { label, class: looks, button, items }: Props = $props()

  const id = $props.id()
  let menu: HTMLElement
</script>

<button type="button" aria-label={label} popovertarget={id} class={looks} style:anchor-name="--{id}">{@render button()}</button>
<!-- centered if the browser has no anchor positioning -->
<div
  bind:this={menu}
  {id}
  popover
  style:position-anchor="--{id}"
  class="m-auto max-w-[calc(100vw-2rem)] min-w-44 rounded-2xl border-2 border-ink bg-inside py-1.5 text-ink [position-try-fallbacks:flip-block,flip-inline,flip-block_flip-inline] supports-[position-area:bottom]:m-0 supports-[position-area:bottom]:my-1.5 supports-[position-area:bottom]:[position-area:bottom_span-right]"
>
  <div class="max-h-[60dvh] overflow-auto px-1.5">{@render items(() => menu.hidePopover())}</div>
</div>
