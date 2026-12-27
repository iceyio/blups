<script lang="ts">
  import type { Face, History, ProjectNow, Snapshot } from '../lib/api'
  import { HEIGHT, spark, WIDTH } from '../lib/spark'
  import { ram, speed } from '../lib/words'

  type Props = { snapshot: Snapshot; history: History; selected: string | null; onchoose: (key: string) => void }
  let { snapshot, history, selected, onchoose }: Props = $props()

  const FACES: Record<Face, string> = { happy: '', sleepy: 'sleepy', stuffed: 'stuffed', fellOver: 'fell over' }

  let list: HTMLUListElement
  let hovered = $state(false)
  let focused = $state(false)
  let shown: string[] = []

  const rows = $derived.by(() => {
    const sorted = snapshot.projects.toSorted((a, b) => b.mem - a.mem)
    if (!hovered && !focused) return sorted
    // don't reorder under the pointer or focus, new ones go last
    const place = new Map(shown.map((key, n) => [key, n]))
    return sorted.sort((a, b) => (place.get(a.key) ?? Infinity) - (place.get(b.key) ?? Infinity) || 0)
  })
  $effect(() => {
    shown = rows.map((project) => project.key)
    // removed rows don't fire blur
    if (focused && !list.contains(document.activeElement)) focused = false
  })
  const shapes = $derived(new Map(rows.map(({ key }) => [key, spark(history[key] ?? [], snapshot.at)])))
  const late = (project: ProjectNow) => project.speed.state === 'slow' || project.speed.state === 'down'

  export function show(keys: string[]) {
    const first = shown.findIndex((key) => keys.includes(key))
    list.querySelectorAll('button')[first]?.focus()
  }
</script>

<ul
  bind:this={list}
  onpointerenter={(event) => (hovered = event.pointerType !== 'touch')}
  onpointerleave={() => (hovered = false)}
  onfocusin={() => (focused = true)}
  onfocusout={(event) => (focused = list.contains(event.relatedTarget as Node | null))}
>
  {#each rows as project (project.key)}
    <li>
      <button
        onclick={() => onchoose(project.key)}
        aria-expanded={selected === project.key}
        style:--jelly="var(--color-jelly-{project.color % 5})"
        class="grid w-full grid-cols-[20px_minmax(0,5.5rem)_4rem_minmax(0,1fr)_4rem] items-center gap-x-2 rounded-xl px-1 py-1.75 text-left hover:bg-inside/50 aria-expanded:bg-inside wide:grid-cols-[20px_minmax(0,7rem)_4.6rem_minmax(0,1fr)_4.9rem] wide:gap-x-2.5 wide:px-2.5"
      >
        <i
          class={[
            'h-4.5 w-5 rounded-[50%_50%_46%_46%/58%_58%_42%_42%]',
            project.presence === 'running' ? 'bg-(--jelly)' : 'border-2 border-dashed border-soft',
          ]}
        ></i>
        <b class="truncate text-lg font-semibold" title={project.name}>{project.name}</b>
        <span>{ram(project, snapshot.memKnown)}</span>
        <!-- the shapes get replaced, a click that starts on one would get lost -->
        <svg viewBox="0 0 {WIDTH} {HEIGHT}" preserveAspectRatio="none" aria-hidden="true" class="pointer-events-none h-6.5 w-full">
          {#each shapes.get(project.key)!.all as points (points)}<polygon {points} class="fill-(--jelly)" />{/each}
          {#each shapes.get(project.key)!.slow as points (points)}<polygon {points} class="fill-bad" />{/each}
        </svg>
        <span data-speed class={['text-right', late(project) && 'font-semibold text-bad']}>{speed(project.speed)}</span>
        <span class="sr-only">{FACES[project.face]}</span>
      </button>
    </li>
  {/each}
</ul>
