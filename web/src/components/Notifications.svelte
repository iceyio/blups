<script lang="ts">
  import { onMount } from 'svelte'
  import { api, type NotificationConfig, type NotificationUpdate, type NotifySecurity } from '../lib/api'

  const DEFAULT_PORTS: Record<NotifySecurity, number> = { starttls: 587, tls: 465, none: 25 }

  let saved = $state<NotificationConfig | null>(null)
  let recoveries = $state(true)
  let discordEnabled = $state(false)
  let webhookUrl = $state('')
  let clearWebhook = $state(false)
  let telegramEnabled = $state(false)
  let botToken = $state('')
  let clearToken = $state(false)
  let chatId = $state('')
  let emailEnabled = $state(false)
  let host = $state('')
  let port = $state(587)
  let security = $state<NotifySecurity>('starttls')
  let username = $state('')
  let password = $state('')
  let clearPassword = $state(false)
  let from = $state('')
  let to = $state('')

  let error = $state('')
  let status = $state('')
  let busy = $state(false)

  function sync(cfg: NotificationConfig) {
    saved = cfg
    recoveries = cfg.recoveries
    discordEnabled = cfg.discord.enabled
    webhookUrl = ''
    clearWebhook = false
    telegramEnabled = cfg.telegram.enabled
    botToken = ''
    clearToken = false
    chatId = cfg.telegram.chatId
    emailEnabled = cfg.email.enabled
    host = cfg.email.host
    port = cfg.email.port
    security = cfg.email.security
    username = cfg.email.username
    password = ''
    clearPassword = false
    from = cfg.email.from
    to = cfg.email.to
  }

  // needs the password again
  const moved = $derived(!!saved && (host.trim() !== saved.email.host || port !== saved.email.port || security !== saved.email.security))

  function dirty(): boolean {
    if (!saved) return false
    return (
      recoveries !== saved.recoveries ||
      discordEnabled !== saved.discord.enabled ||
      webhookUrl !== '' ||
      clearWebhook ||
      telegramEnabled !== saved.telegram.enabled ||
      botToken !== '' ||
      clearToken ||
      chatId !== saved.telegram.chatId ||
      emailEnabled !== saved.email.enabled ||
      host !== saved.email.host ||
      port !== saved.email.port ||
      security !== saved.email.security ||
      username !== saved.email.username ||
      password !== '' ||
      clearPassword ||
      from !== saved.email.from ||
      to !== saved.email.to
    )
  }

  function buildUpdate(): NotificationUpdate {
    const discord: NonNullable<NotificationUpdate['discord']> = { enabled: discordEnabled }
    if (clearWebhook) discord.webhookUrl = null
    else if (webhookUrl) discord.webhookUrl = webhookUrl

    const telegram: NonNullable<NotificationUpdate['telegram']> = { enabled: telegramEnabled, chatId }
    if (clearToken) telegram.botToken = null
    else if (botToken) telegram.botToken = botToken

    const email: NonNullable<NotificationUpdate['email']> = {
      enabled: emailEnabled,
      host,
      port: Number(port) || 0,
      security,
      username,
      from,
      to,
    }
    if (clearPassword) email.password = null
    else if (password) email.password = password

    return { recoveries, discord, telegram, email }
  }

  function changeSecurity(next: NotifySecurity) {
    if (Object.values(DEFAULT_PORTS).includes(Number(port))) port = DEFAULT_PORTS[next]
    security = next
  }

  async function save(announce = true): Promise<boolean> {
    busy = true
    error = status = ''
    try {
      sync(await api.saveNotifications(buildUpdate()))
      if (announce) status = 'saved.'
      return true
    } catch (failed) {
      error = (failed as Error).message
      return false
    } finally {
      busy = false
    }
  }

  async function sendTest() {
    if (dirty() && !(await save(false))) return
    busy = true
    error = ''
    status = 'sending test'
    try {
      const { results } = await api.testNotifications()
      const failed = results.filter((r) => !r.ok)
      if (failed.length) {
        status = ''
        error = failed.map((r) => `${r.channel}: ${r.error ?? 'failed.'}`).join(' ')
      } else {
        status = `test sent to ${results.map((r) => r.channel).join(', ')}.`
      }
    } catch (failed) {
      status = ''
      error = (failed as Error).message
    } finally {
      busy = false
    }
  }

  onMount(async () => {
    try {
      sync(await api.notifications())
    } catch (failed) {
      error = (failed as Error).message
    }
  })

  const uid = $props.id()
  const webhookId = `${uid}-webhook`
  const tokenId = `${uid}-token`
  const passwordId = `${uid}-password`
  const showRecovery = $derived(discordEnabled || telegramEnabled || emailEnabled || saved?.discord.enabled || saved?.telegram.enabled || saved?.email.enabled)
</script>

<fieldset class="mt-7 grid gap-3">
  <legend class="mb-2 font-medium">alert notifications</legend>
  {#if saved}
    <form class="grid gap-3" onsubmit={(event) => (event.preventDefault(), save())}>
      <label class="flex cursor-pointer items-center gap-2.5">
        <input type="checkbox" class="size-4.5 accent-ink" bind:checked={discordEnabled} />
        <span>discord</span>
      </label>
      {#if discordEnabled}
        <div class="grid gap-1.5 pl-7">
          <div class="flex items-center justify-between gap-2 text-sm text-soft">
            <label for={webhookId}>webhook url</label>
            {#if saved.discord.hasWebhookUrl && !webhookUrl && !clearWebhook}
              <button type="button" class="link text-ink" aria-label="clear webhook url" onclick={() => (clearWebhook = true)}>clear</button>
            {/if}
          </div>
          <input
            id={webhookId}
            class="field placeholder:text-soft"
            type="password"
            autocomplete="off"
            placeholder={saved.discord.hasWebhookUrl && !clearWebhook ? 'saved' : 'https://discord.com/api/webhooks/...'}
            bind:value={webhookUrl}
            oninput={() => (clearWebhook = false)}
          />
        </div>
      {/if}

      <label class="flex cursor-pointer items-center gap-2.5">
        <input type="checkbox" class="size-4.5 accent-ink" bind:checked={telegramEnabled} />
        <span>telegram</span>
      </label>
      {#if telegramEnabled}
        <div class="grid gap-3 pl-7">
          <div class="grid gap-1.5">
            <div class="flex items-center justify-between gap-2 text-sm text-soft">
              <label for={tokenId}>bot token</label>
              {#if saved.telegram.hasBotToken && !botToken && !clearToken}
                <button type="button" class="link text-ink" aria-label="clear bot token" onclick={() => (clearToken = true)}>clear</button>
              {/if}
            </div>
            <input
              id={tokenId}
              class="field placeholder:text-soft"
              type="password"
              autocomplete="off"
              placeholder={saved.telegram.hasBotToken && !clearToken ? 'saved' : '123456:ABC...'}
              bind:value={botToken}
              oninput={() => (clearToken = false)}
            />
          </div>
          <label class="grid gap-1.5">
            <span class="text-sm text-soft">chat id</span>
            <input class="field placeholder:text-soft" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" bind:value={chatId} />
          </label>
        </div>
      {/if}

      <label class="flex cursor-pointer items-center gap-2.5">
        <input type="checkbox" class="size-4.5 accent-ink" bind:checked={emailEnabled} />
        <span>email</span>
      </label>
      {#if emailEnabled}
        <div class="grid gap-3 pl-7">
          <label class="grid gap-1.5">
            <span class="text-sm text-soft">smtp host</span>
            <input class="field placeholder:text-soft" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" bind:value={host} />
          </label>
          <div class="grid grid-cols-2 gap-3">
            <label class="grid gap-1.5">
              <span class="text-sm text-soft">port</span>
              <input class="field" type="number" min="1" max="65535" bind:value={port} />
            </label>
            <label class="grid gap-1.5">
              <span class="text-sm text-soft">security</span>
              <select class="field" value={security} onchange={(event) => changeSecurity(event.currentTarget.value as NotifySecurity)}>
                <option value="starttls">starttls</option>
                <option value="tls">tls</option>
                <option value="none">none</option>
              </select>
            </label>
          </div>
          <label class="grid gap-1.5">
            <span class="text-sm text-soft">username</span>
            <input class="field placeholder:text-soft" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" bind:value={username} />
          </label>
          <div class="grid gap-1.5">
            <div class="flex items-center justify-between gap-2 text-sm text-soft">
              <label for={passwordId}>password</label>
              {#if saved.email.hasPassword && !password && !clearPassword}
                <button type="button" class="link text-ink" aria-label="clear password" onclick={() => (clearPassword = true)}>clear</button>
              {/if}
            </div>
            <input
              id={passwordId}
              class="field placeholder:text-soft"
              type="password"
              autocomplete="off"
              placeholder={saved.email.hasPassword && !clearPassword ? (moved ? 'enter it again' : 'saved') : ''}
              bind:value={password}
              oninput={() => (clearPassword = false)}
            />
          </div>
          <label class="grid gap-1.5">
            <span class="text-sm text-soft">from</span>
            <input class="field placeholder:text-soft" type="email" autocomplete="off" autocapitalize="off" spellcheck="false" bind:value={from} />
          </label>
          <label class="grid gap-1.5">
            <span class="text-sm text-soft">to</span>
            <input class="field placeholder:text-soft" type="email" autocomplete="off" autocapitalize="off" spellcheck="false" bind:value={to} />
          </label>
        </div>
      {/if}

      {#if showRecovery}
        <label class="mt-1 flex cursor-pointer items-center gap-2.5">
          <input type="checkbox" class="size-4.5 accent-ink" bind:checked={recoveries} />
          <span>notify on recovery</span>
        </label>
      {/if}

      <div class="mt-1 flex flex-wrap items-center gap-2">
        <button class="button button-main disabled:opacity-60" disabled={busy}>save</button>
        <button type="button" class="button disabled:opacity-60" disabled={busy} onclick={sendTest}>send test</button>
      </div>
    </form>
  {/if}
  {#if error}<p role="alert" class="font-semibold text-bad">{error}</p>{/if}
  <p role="status" class="empty:hidden">{status}</p>
</fieldset>
