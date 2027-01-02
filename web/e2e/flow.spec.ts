import { expect, frames, news, setUp, settled, test } from './jar.ts'

test.describe('slow', () => {
  test.use({ scene: 'slow' })

  test('the latest lines first, and an alert goes to the line where it began', async ({ page, server }) => {
    await setUp(page, server)
    await expect(news(page)).toHaveText(/^discourse is responding slowly/, { timeout: 120_000 })
    const toast = page.getByRole('button', { name: 'discourse responses got slow' })
    await expect(toast).toBeVisible()
    await page.screenshot({ path: test.info().outputPath('toast.png') })
    await toast.click()
    await expect(page.getByText(/^\d\d:\d\d, responses got slow$/)).toBeInViewport()
    await expect(page.getByRole('button', { name: 'more, alerts: 1 unread' })).toBeVisible()
    // next to the lid
    await page.mouse.click(20, 20)
    await expect(page.getByRole('region', { name: 'discourse' })).toHaveCount(0)
    await settled(page)
    // center of the jar, discourse is the biggest
    await page.locator('canvas').hover()
    await page.mouse.down()
    await expect(page.getByRole('region', { name: 'discourse' }), 'before it is let go').toBeVisible()
    await page.mouse.up()
    await expect(page.getByRole('heading', { name: 'discourse', exact: true })).toBeFocused()
    await expect(page.getByRole('button', { name: 'latest' })).toHaveCount(0)
    const room = await page.locator('[data-scrolls]').evaluate((panel) => [panel.scrollHeight, panel.clientHeight])
    expect(room[0], 'only the logs scroll, not the panel around them').toBe(room[1])

    await page.getByRole('button', { name: 'more' }).click()
    await page.getByRole('button', { name: /^alerts/ }).click()
    await page.getByRole('button', { name: /high ram use/ }).click()
    await expect(page.getByRole('dialog')).toHaveCount(0)
    await expect(page.getByText(/^\d\d:\d\d, ram use went above normal$/)).toBeInViewport()
    // still read after a reload
    await expect(page.getByRole('button', { name: 'more', exact: true })).toBeVisible()
    await page.reload()
    await expect(page.getByRole('button', { name: 'more', exact: true })).toBeVisible()
    await page.getByRole('button', { name: 'more', exact: true }).click()
    await page.mouse.click(20, 20)
    await expect(page.getByRole('button', { name: 'hide' })).toBeHidden()
    await expect(page.getByRole('region', { name: 'discourse' }), 'that only closed the menu').toBeVisible()
    await page.locator('canvas').click({ position: { x: 60, y: 60 } })
    await expect(page.getByRole('region', { name: 'discourse' })).toHaveCount(0)
    await page.screenshot({ path: test.info().outputPath('jumped.png') })
  })
})

test.describe('down', () => {
  test.use({ scene: 'down' })

  for (const [width, height] of [[1360, 640], [390, 860]]) {
    test(`a crash is in view, though it is the last line, ${width} px wide`, async ({ page, server }) => {
      await page.setViewportSize({ width, height })
      await setUp(page, server)
      await expect(news(page)).toHaveText(/^discord-bot crashed/, { timeout: 30_000 })
      await page.getByRole('button', { name: /^discord-bot/ }).first().click()
      await page.getByRole('button', { name: /^more, alerts/ }).click()
      await page.getByRole('button', { name: /^alerts/ }).click()
      await page.getByRole('button', { name: /exited with code/ }).first().click()
      await expect(page.getByText(/^\d\d:\d\d, exited with code \d+/)).toBeInViewport()
    })
  }

  test('without a pointer', async ({ page, server }) => {
    await setUp(page, server)
    await expect(news(page)).toHaveText(/^discord-bot crashed/, { timeout: 30_000 })
    const press = (key: string) => page.keyboard.press(key)
    const tabTo = async (role: 'button' | 'textbox', name: string | RegExp) => {
      const target = page.getByRole(role, { name })
      for (let n = 0; n < 40; n++) {
        await press('Tab')
        if (await target.evaluateAll((all) => all.includes(document.activeElement as HTMLElement))) return
      }
      throw new Error(`no way to ${name} with the Tab key`)
    }

    await tabTo('button', /^discourse/)
    await press('Enter')
    await expect(page.getByRole('region', { name: 'discourse' })).toBeVisible()
    await tabTo('button', 'show all')
    await press('Enter')
    await tabTo('button', /^db$/)
    await press('Enter')
    await expect(page.getByRole('button', { name: 'show db' })).toBeFocused()
    await expect(page.getByRole('log')).not.toContainText('GET /')
    await expect(page.getByRole('log')).toContainText('checkpoint')

    const filter = page.getByRole('textbox', { name: 'filter logs' })
    await filter.fill('no-such-log-line')
    await expect(page.getByText('no matching log lines.')).toBeVisible()
    await page.getByRole('button', { name: 'clear filter' }).click()
    await expect(page.getByRole('log')).toContainText('checkpoint')

    await tabTo('button', 'more')
    await press('Enter')
    await tabTo('button', 'settings')
    await press('Enter')
    await tabTo('textbox', 'name')
    await press('Control+A')
    await page.keyboard.type('my forum')
    await press('Enter')
    await expect(page.getByRole('dialog').getByRole('status')).toHaveText('saved.')
    await press('Escape')
    await expect(page.getByRole('heading', { name: 'my forum' })).toBeVisible()

    await page.reload()
    await page.getByRole('heading', { name: 'my forum' }).waitFor()
    await tabTo('button', /^back$/)
    await press('Enter')
    await tabTo('button', /^discord-bot/)
    await press('Enter')
    await tabTo('button', 'got it')
    await press('Enter')
    await expect(news(page)).toHaveText("no problems detected.")
    await expect(page.getByRole('button', { name: 'got it' })).toHaveCount(0)
  })
})

test('docker goes away', async ({ page, server }) => {
  await setUp(page, server)
  await expect(page.getByRole('button', { name: /^discourse/ })).toBeVisible()
  await server.stopDocker()
  await expect(news(page)).toHaveText("can't reach docker.", { timeout: 30_000 })
  await expect(page.locator('.grayscale canvas')).toBeVisible()
  await expect(page.getByText('is it running, and may blups use its socket?')).toBeVisible()
})

test('blups goes away and comes back', async ({ page, server }) => {
  await setUp(page, server)
  await server.stopBlups()
  const notice = page.getByRole('status').filter({ hasText: 'lost touch with the server, trying again' })
  await expect(notice).toBeVisible()
  await expect(page.getByRole('button', { name: /^discourse/ }), 'what was there stays').toBeVisible()
  await server.startBlupsAgain()
  await expect(notice).toBeHidden({ timeout: 30_000 })
  await expect(news(page)).toHaveText("no problems detected.")
})

test.describe('forty', () => {
  test.use({ scene: 'forty' })

  test('all forty can be opened, and the jar gets quiet', async ({ page, server }) => {
    await setUp(page, server)
    await settled(page)
    for (let n = 0; n < 40; n++) {
      const name = `app-${String(n).padStart(2, '0')}`
      await page.getByRole('button', { name: new RegExp(`^${name}`) }).click()
      await expect(page.getByRole('region', { name })).toBeVisible()
      await page.getByRole('button', { name: 'back', exact: true }).click()
    }
    await settled(page)
  })
})

test('only a short wobble now and then when nothing happens', async ({ page, server }) => {
  await setUp(page, server)
  await page.getByRole('button', { name: /^discourse/ }).click()
  await settled(page)
  const before = await frames(page)
  await page.waitForTimeout(10_000)
  const asked = (await frames(page)) - before
  expect(asked, 'it is alive').toBeGreaterThan(0)
  expect(asked, 'and rests most of the time').toBeLessThan(200)
})

test('a graph that changes under the pointer does not swallow the click', async ({ page, server }) => {
  await setUp(page, server)
  const graph = page.getByRole('button', { name: /^discourse/ }).locator('svg')
  await graph.locator('polygon').first().waitFor()
  await settled(page)
  const { x, y, width, height } = (await graph.boundingBox())!
  await page.mouse.move(x + width / 2, y + height - 4)
  await page.mouse.down()
  // what a new minute triggers
  await graph.evaluate((svg) => svg.replaceChildren(...[...svg.children].map((shape) => shape.cloneNode())))
  await page.mouse.up()
  await expect(page.getByRole('region', { name: 'discourse' })).toBeVisible()
})
