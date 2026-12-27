export type Slot = { key: string; mem: number; trouble: boolean }

// still ~44x44 px after getting squashed
export const MIN_AREA = 50 * 50

// how much the minimum sizes may add before the small ones get merged
const MOST_EXTRA = 0.1

export function pack(slots: Slot[], pxPerByte: number, usedPx: number): { alone: string[]; little: string[] } {
  const extra = (mem: number) => Math.max(0, MIN_AREA - mem * pxPerByte)
  const small = slots.filter((slot) => !slot.trouble && extra(slot.mem) > 0).sort((a, b) => a.mem - b.mem)
  let alone = slots.reduce((sum, slot) => sum + extra(slot.mem), 0)
  let shared = 0
  let count = 0
  while (count < small.length && alone + (count ? extra(shared) : 0) > MOST_EXTRA * usedPx) {
    const { mem } = small[count++]
    alone -= extra(mem)
    shared += mem
  }
  // merging just one does nothing
  const little = count > 1 ? small.slice(0, count).map((slot) => slot.key) : []
  return { alone: slots.map((slot) => slot.key).filter((key) => !little.includes(key)), little }
}
