// idle animation: blinking, looking around, wobbling
import type { Face } from '../api'

export const BEAT = 130
export const WOBBLE = 54

// `look`: -1 left, 1 right
export type Mood = { open: boolean; look: number }

// deterministic random, 0 to 1
function chance(a: number, b: number): number {
  const x = Math.sin(a * 12.9898 + b * 78.233) * 43758.5453
  return x - Math.floor(x)
}

// the key seeds the rhythm. no beat = no movement
export function mood(face: Face | null, key: string, beat: number | null): Mood {
  const awake = face !== 'sleepy'
  // other faces have no open eyes
  if (beat === null || (face !== 'happy' && face !== 'sleepy')) return { open: awake, look: 0 }
  let seed = 7
  for (const letter of key) seed = (seed * 31 + letter.codePointAt(0)!) % 9973
  // blink every 2.1 to 3.6s, eyes move during a blink
  const every = 16 + (seed % 12)
  const turn = Math.floor((beat + seed) / every)
  const at = (beat + seed) % every
  const luck = chance(seed, turn)
  const look = [-1, 0, 0, 1][Math.floor(chance(turn, seed) * 4)]
  if (awake) return { open: at !== 0 && !(at === 2 && luck < 0.3), look }
  const peeks = at < 7 && luck < 0.5
  return { open: peeks, look: peeks ? look : 0 }
}

export function stretch(frame: number, height: number): number {
  const part = Math.min(1, frame / WOBBLE)
  const most = Math.min(0.06, 9 / Math.max(1, height))
  return 1 - most * Math.sin(part * Math.PI * 5) * (1 - part)
}
