<script lang="ts">
  import type { Elsewhere } from '../lib/api'

  type Props = { all: Elsewhere[]; onopen: (key: string) => void; onunhide: (key: string) => void }
  let { all, onopen, onunhide }: Props = $props()
</script>

{#if all.length}
  <details class="mt-4 px-1 wide:px-3">
    <summary class="cursor-pointer text-soft">hidden and gone</summary>
    <ul class="mt-2 grid gap-2">
      {#each all as { key, name, hidden, gone } (key)}
        <li class="flex flex-wrap gap-x-4">
          {#if gone}
            <button class="link min-w-0 wrap-anywhere" aria-label="open {name}" onclick={() => onopen(key)}>{name}</button>
            <span class="text-soft">gone</span>
          {:else}
            <span class="min-w-0 wrap-anywhere">{name}</span>
          {/if}
          {#if hidden}
            <span class="text-soft">hidden</span>
            <button class="link" aria-label="show again: {name}" onclick={() => onunhide(key)}>show again</button>
          {/if}
        </li>
      {/each}
    </ul>
  </details>
{/if}
