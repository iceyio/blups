<script lang="ts">
  import type { Host } from '../lib/api'
  import { bytes } from '../lib/format'
  import Menu from './Menu.svelte'

  type Props = { text: string; host: Host; onsettings: () => void; onlogout: () => void }
  let { text, host, onsettings, onlogout }: Props = $props()

  const used = $derived(host.memTotal - host.memAvailable)
  // "2.7 of 4 gb" if the unit is the same
  const ram = $derived.by(() => {
    const [amount, unit] = bytes(used).split(' ')
    const total = bytes(host.memTotal)
    return `${total.endsWith(unit) ? amount : `${amount} ${unit}`} of ${total}`
  })
</script>

<header>
  <div class="flex flex-wrap items-center gap-x-4">
    <span class="text-2xl font-semibold">blups</span>
    <!-- own line on phones -->
    <span class="order-last basis-full text-soft wide:order-none wide:ml-auto wide:basis-auto">ram {ram}, cpu {Math.round(host.cpuPct)}%, disk {Math.round(host.diskPct)}%</span>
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
  <div aria-live="polite">
    <h1 class="mt-6 mb-6 text-[clamp(28px,3vw,40px)] leading-[1.1] font-semibold text-balance">{text}</h1>
  </div>
</header>
