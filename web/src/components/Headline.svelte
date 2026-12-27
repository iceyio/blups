<script lang="ts">
  import type { Host } from '../lib/api'
  import { bytes } from '../lib/format'

  let { text, host }: { text: string; host: Host } = $props()

  const used = $derived(host.memTotal - host.memAvailable)
  // "2.7 of 4 gb" if the unit is the same
  const ram = $derived.by(() => {
    const [amount, unit] = bytes(used).split(' ')
    const total = bytes(host.memTotal)
    return `${total.endsWith(unit) ? amount : `${amount} ${unit}`} of ${total}`
  })
</script>

<header>
  <div class="flex flex-wrap items-baseline justify-between gap-x-6">
    <span class="text-2xl font-semibold">blups</span>
    <span class="text-soft">ram {ram}, cpu {Math.round(host.cpuPct)}%, disk {Math.round(host.diskPct)}%</span>
  </div>
  <div aria-live="polite">
    <h1 class="mt-5 mb-4 text-[clamp(28px,3vw,40px)] leading-[1.1] font-semibold text-balance">{text}</h1>
  </div>
</header>
