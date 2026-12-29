<script lang="ts">
  import type { Incident } from '../lib/api'
  import { trouble } from '../lib/words'

  type Props = {
    incidents: Incident[]
    listed: 'loading' | 'yes' | 'failed'
    now: number
    current: Incident | null
    onselect: (incident: Incident) => void
    onretry: () => void
  }
  let { incidents, listed, now, current, onselect, onretry }: Props = $props()
</script>

<ul class="-mx-3 grid">
  {#each incidents as incident (incident.id)}
    <li>
      <button
        class={['flex w-full items-baseline justify-between gap-4 rounded-xl px-3 py-3 text-left hover:bg-page/50', !incident.read && 'font-semibold']}
        aria-current={current?.id === incident.id}
        onclick={() => onselect(incident)}
      >
        <span class="flex items-baseline gap-2.5">
          {#if !incident.read}<i class="size-2.5 flex-none rounded-full bg-ink"><span class="sr-only">unread: </span></i>{/if}
          {trouble(incident, now)}
        </span>
        <span aria-hidden="true" class="link whitespace-nowrap">see logs</span>
      </button>
    </li>
  {:else}
    <li class="px-3 text-soft">
      {#if listed === 'yes'}
        no alerts so far.
      {:else if listed === 'loading'}
        <span class="late">loading alerts</span>
      {:else}
        the alerts did not load. <button class="link" onclick={onretry}>try again</button>
      {/if}
    </li>
  {/each}
</ul>
