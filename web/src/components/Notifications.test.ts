import { cleanup, render, screen } from '@testing-library/svelte'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, test, vi } from 'vitest'
import type { NotificationConfig } from '../lib/api'
import { refuse, serve } from '../lib/testing'
import Notifications from './Notifications.svelte'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const empty: NotificationConfig = {
  recoveries: true,
  discord: { enabled: false, hasWebhookUrl: false },
  telegram: { enabled: false, hasBotToken: false, chatId: '' },
  email: {
    enabled: false,
    host: '',
    port: 587,
    security: 'starttls',
    username: '',
    hasPassword: false,
    from: '',
    to: '',
  },
}

const stored: NotificationConfig = {
  recoveries: true,
  discord: { enabled: true, hasWebhookUrl: true },
  telegram: { enabled: true, hasBotToken: true, chatId: '42' },
  email: {
    enabled: false,
    host: 'smtp.example.com',
    port: 587,
    security: 'starttls',
    username: 'ops',
    hasPassword: true,
    from: 'blups@example.com',
    to: 'ops@example.com',
  },
}

test('shows saved secrets as placeholder without leaking them into input values', async () => {
  serve({ 'GET /api/notifications': stored })
  render(Notifications)
  const webhook = (await screen.findByLabelText('webhook url')) as HTMLInputElement
  const token = screen.getByLabelText('bot token') as HTMLInputElement
  expect([webhook.value, webhook.placeholder]).toEqual(['', 'saved'])
  expect([token.value, token.placeholder]).toEqual(['', 'saved'])
})

test('preserves omitted secrets, clears on clear, and sends test', async () => {
  const routes: Record<string, unknown> = {
    'GET /api/notifications': stored,
    'PATCH /api/notifications': { ...stored, telegram: { ...stored.telegram, chatId: '99' } },
    'POST /api/notifications/test': { results: [{ channel: 'discord', ok: true, error: null }, { channel: 'telegram', ok: true, error: null }] },
  }
  const asked = serve(routes)
  render(Notifications)
  const chatId = await screen.findByLabelText('chat id')
  await userEvent.clear(chatId)
  await userEvent.type(chatId, '99')
  await userEvent.click(screen.getByRole('button', { name: 'send test' }))
  await screen.findByText('test sent to discord, telegram.')

  const patch = asked.find(({ route }) => route === 'PATCH /api/notifications')!.body as Record<string, Record<string, unknown>>
  expect(patch.discord.webhookUrl).toBeUndefined()
  expect(patch.telegram.botToken).toBeUndefined()
  expect(patch.telegram.chatId).toBe('99')

  // clear webhook secret sends null
  routes['PATCH /api/notifications'] = { ...stored, discord: { enabled: false, hasWebhookUrl: false } }
  await userEvent.click(screen.getByRole('button', { name: 'clear webhook url' }))
  await userEvent.click(screen.getByRole('checkbox', { name: 'discord' }))
  await userEvent.click(screen.getByRole('button', { name: 'save' }))
  await screen.findByText('saved.')
  const clearPatch = asked.filter(({ route }) => route === 'PATCH /api/notifications').at(-1)!.body as Record<string, Record<string, unknown>>
  expect(clearPatch.discord).toEqual({ enabled: false, webhookUrl: null })
})

test('shows validation and test failure messages', async () => {
  const routes: Record<string, unknown> = {
    'GET /api/notifications': empty,
    'PATCH /api/notifications': refuse(400, 'enter a discord webhook url.'),
    'POST /api/notifications/test': { results: [{ channel: 'discord', ok: false, error: 'discord returned 404.' }] },
  }
  serve(routes)
  render(Notifications)
  await userEvent.click(await screen.findByRole('checkbox', { name: 'discord' }))
  await userEvent.click(screen.getByRole('button', { name: 'save' }))
  expect((await screen.findByRole('alert')).textContent).toBe('enter a discord webhook url.')

  routes['PATCH /api/notifications'] = { ...empty, discord: { enabled: true, hasWebhookUrl: true } }
  await userEvent.type(screen.getByLabelText('webhook url'), 'https://discord.com/api/webhooks/1/x')
  await userEvent.click(screen.getByRole('button', { name: 'save' }))
  await screen.findByText('saved.')
  await userEvent.click(screen.getByRole('button', { name: 'send test' }))
  expect((await screen.findByRole('alert')).textContent).toBe('discord: discord returned 404.')
})

test('another mail server needs the password again', async () => {
  serve({ 'GET /api/notifications': { ...stored, email: { ...stored.email, enabled: true } } })
  render(Notifications)
  const password = (await screen.findByLabelText('password')) as HTMLInputElement
  const host = screen.getByLabelText('smtp host')
  expect(password.placeholder).toBe('saved')
  await userEvent.type(host, '.org')
  expect(password.placeholder).toBe('enter it again')
  await userEvent.type(host, '{Backspace>4/}')
  expect(password.placeholder).toBe('saved')
})
