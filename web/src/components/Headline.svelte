<script lang="ts">
  import type { Host } from '../lib/api'
  import { bytes, since } from '../lib/format'
  import Logo from './Logo.svelte'
  import Menu from './Menu.svelte'

  type Props = { text: string; host: Host; now: number; diskLow?: boolean; onsettings: () => void; onlogout: () => void }
  let { text, host, now, diskLow = false, onsettings, onlogout }: Props = $props()

  const used = $derived(host.memTotal - host.memAvailable)
  // "2.7 of 4 gb" if the unit is the same
  const ram = $derived.by(() => {
    const [amount, unit] = bytes(used).split(' ')
    const total = bytes(host.memTotal)
    return `${total.endsWith(unit) ? amount : `${amount} ${unit}`} of ${total}`
  })
</script>

<header class="mb-4">
  <div class="flex flex-wrap items-center gap-x-4">
    <h1><Logo class="h-10" /></h1>
    <!-- own line on phones -->
    <span class="order-last basis-full text-soft wide:order-none wide:ml-auto wide:basis-auto">ram {ram}, cpu {Math.round(host.cpuPct)}%, <span class={diskLow ? 'font-semibold text-bad' : ''}>disk {Math.round(host.diskPct)}%</span>{host.booted === null ? '' : `, up ${since(host.booted, now)}`}</span>
    <Menu label="menu" class="-mr-3 ml-auto grid size-9.5 flex-none place-content-center rounded-full hover:bg-inside/60 wide:ml-0">
      {#snippet button()}
        <svg viewBox="0 0 24 24" aria-hidden="true" class="size-6 fill-none stroke-ink" stroke-linecap="round">
          <circle cx="12" cy="12" r="5.5" stroke-width="3.4" />
          <path d="M12 4.5V2.5M12 19.5v2M4.5 12h-2M19.5 12h2M6.7 6.7 5.3 5.3M17.3 17.3l1.4 1.4M6.7 17.3l-1.4 1.4M17.3 6.7l1.4-1.4" stroke-width="3.6" />
        </svg>
      {/snippet}
      {#snippet items(close)}
        <button class="menu-item" onclick={() => (close(), onsettings())}>settings</button>
        <button class="menu-item" onclick={() => (close(), onlogout())}>sign out</button>
      {/snippet}
    </Menu>
  </div>
  <!-- for screen readers, everyone else sees the jar -->
  <p aria-live="polite" class="sr-only">{text}</p>
</header>
