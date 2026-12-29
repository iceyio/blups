import type { Incident, Problem, ProjectNow, Snapshot } from './api'

export type Alert = { project: Pick<ProjectNow, 'key' | 'name' | 'color'>; kind: Incident['kind']; container: string | null }
// no `alert` means it's an error
export type Toast = { id: number; text: string; alert: Alert | null; left: number }

const SECONDS = 10
const MOST = 4

let last = 0

class Toasts {
  all = $state.raw<Toast[]>([])

  // replaces a toast with the same text
  add(text: string, alert: Alert | null = null) {
    const others = this.all.filter((toast) => toast.text !== text || toast.alert?.project.key !== alert?.project.key)
    this.all = [...others, { id: ++last, text, alert, left: SECONDS }].slice(-MOST)
  }

  drop(id: number) {
    this.all = this.all.filter((toast) => toast.id !== id)
  }

  clear() {
    this.all = []
  }

  age() {
    this.all = this.all.map((toast) => ({ ...toast, left: toast.left - 1 })).filter(({ left }) => left > 0)
  }
}

export const toasts = new Toasts()

// only these get saved as incidents. memory limit alerts flap too much
const KINDS: Partial<Record<Problem['kind'], Incident['kind']>> = { fellOver: 'crash', notAnswering: 'notAnswering', slow: 'slow', ramJump: 'ramJump' }

export function begun(before: Snapshot, now: Snapshot): Alert[] {
  const all = ({ projects }: Snapshot): Alert[] =>
    projects.flatMap(({ key, name, color, problems }) =>
      problems.flatMap((problem) => {
        const kind = KINDS[problem.kind]
        return kind ? [{ project: { key, name, color }, kind, container: 'container' in problem ? problem.container : null }] : []
      }),
    )
  const same = ({ project, kind, container }: Alert) => JSON.stringify([project.key, kind, container])
  const old = new Set(all(before).map(same))
  return all(now).filter((alert) => !old.has(same(alert)))
}
