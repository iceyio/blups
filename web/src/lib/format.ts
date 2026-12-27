// decimal, like hosting providers
export function bytes(n: number): string {
  const mb = Math.round(n / 1e6)
  return mb < 1000 ? `${mb} MB` : `${Number((n / 1e9).toFixed(1))} GB`
}

const time = new Intl.DateTimeFormat('en', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })

export const clock = (ms: number): string => time.format(ms)

const precise = new Intl.DateTimeFormat('en', { timeStyle: 'medium', hourCycle: 'h23' })

export const seconds = (ms: number): string => precise.format(ms)

export function ago(ms: number, now: number): string {
  const minutes = Math.floor((now - ms) / 60_000)
  if (minutes < 1) return 'just now'
  const [count, unit] =
    minutes < 60
      ? [minutes, 'minute']
      : minutes < 24 * 60
        ? [Math.floor(minutes / 60), 'hour']
        : [Math.floor(minutes / (24 * 60)), 'day']
  return `${count} ${unit}${count === 1 ? '' : 's'} ago`
}
