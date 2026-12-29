// decimal, like hosting providers
export function bytes(n: number): string {
  const mb = Math.round(n / 1e6)
  return mb < 1000 ? `${mb} MB` : `${Number((n / 1e9).toFixed(1))} GB`
}

const time = new Intl.DateTimeFormat('en', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })

export const clock = (ms: number): string => time.format(ms)

const precise = new Intl.DateTimeFormat('en', { timeStyle: 'medium', hourCycle: 'h23' })

export const seconds = (ms: number): string => precise.format(ms)

export function since(ms: number, now: number): string {
  const minutes = Math.max(0, Math.floor((now - ms) / 60_000))
  if (minutes < 60) return `${minutes} min`
  const hours = Math.floor(minutes / 60)
  if (hours < 48) return `${hours} h`
  return `${Math.floor(hours / 24)} days`
}
