import { expect, frames, setUp, settled, test } from './jar.ts'

test.describe('slow', () => {
  test.use({ scene: 'slow' })

  test('from the headline to the line where it began, in one click', async ({ page, server }) => {
    await setUp(page, server)
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(/^discourse is sleepy/, { timeout: 120_000 })
    await settled(page)
    // center of the jar, discourse is the biggest
    await page.locator('canvas').click()
    await expect(page.getByRole('region', { name: 'discourse' })).toBeVisible()
    await expect(page.getByText(/^\d\d:\d\d, this is where it got slow$/)).toBeInViewport()
    const room = await page.getByRole('region', { name: 'discourse' }).evaluate((panel) => [panel.scrollHeight, panel.clientHeight])
    expect(room[0], 'only the logs scroll, not the panel around them').toBe(room[1])
  })
})

test.describe('down', () => {
  test.use({ scene: 'down' })

  for (const [width, height] of [[1360, 640], [390, 860]]) {
    test(`a crash is in view, though it is the last line, ${width} px wide`, async ({ page, server }) => {
      await page.setViewportSize({ width, height })
      await setUp(page, server)
      await expect(page.getByRole('heading', { level: 1 })).toHaveText(/^discord-bot (just )?fell over/, { timeout: 30_000 })
      await page.getByRole('button', { name: /^discord-bot/ }).first().click()
      await expect(page.getByText(/^\d\d:\d\d, exited with code \d+/)).toBeInViewport()
    })
  }

  test('without a pointer', async ({ page, server }) => {
    await setUp(page, server)
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(/^discord-bot (just )?fell over/, { timeout: 30_000 })
    const press = (key: string) => page.keyboard.press(key)
    const tabTo = async (role: 'button' | 'combobox' | 'textbox', name: string | RegExp) => {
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
    await tabTo('combobox', 'show')
    await page.keyboard.type('db')
    await expect(page.getByRole('combobox', { name: 'show' })).toHaveValue(/db/)
    await expect(page.getByRole('log')).not.toContainText('GET /')
    await expect(page.getByRole('log')).toContainText('checkpoint')

    await page.getByRole('tab', { name: 'logs' }).focus()
    await press('ArrowLeft')
    await tabTo('textbox', 'name')
    await press('Control+A')
    await page.keyboard.type('my forum')
    await press('Enter')
    await expect(page.getByRole('heading', { name: 'my forum' })).toBeVisible()

    await page.reload()
    await page.getByRole('heading', { name: 'my forum' }).waitFor()
    await tabTo('button', 'all projects')
    await press('Enter')
    await tabTo('button', /^discord-bot/)
    await press('Enter')
    await tabTo('button', 'got it')
    await press('Enter')
    await expect(page.getByRole('heading', { level: 1 })).toHaveText("everyone's comfy.")
    await expect(page.getByRole('button', { name: 'got it' })).toHaveCount(0)
  })
})

test('docker goes away', async ({ page, server }) => {
  await setUp(page, server)
  await expect(page.getByRole('button', { name: /^discourse/ })).toBeVisible()
  await server.stopDocker()
  await expect(page.getByRole('heading', { level: 1 })).toHaveText("can't reach docker.", { timeout: 30_000 })
  await expect(page.locator('.grayscale canvas')).toBeVisible()
  await expect(page.getByText('is docker running, and may blups use its socket?')).toBeVisible()
})

test('blups goes away and comes back', async ({ page, server }) => {
  await setUp(page, server)
  await server.stopBlups()
  const notice = page.getByRole('status').filter({ hasText: 'lost touch with the server, trying again' })
  await expect(notice).toBeVisible()
  await expect(page.getByRole('button', { name: /^discourse/ }), 'what was there stays').toBeVisible()
  await server.startBlupsAgain()
  await expect(notice).toBeHidden({ timeout: 30_000 })
  await expect(page.getByRole('heading', { level: 1 })).toHaveText("everyone's comfy.")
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
      await page.getByRole('button', { name: 'all projects' }).click()
    }
    await settled(page)
  })
})

test('quiet when nothing happens', async ({ page, server }) => {
  await setUp(page, server)
  await page.getByRole('button', { name: /^discourse/ }).click()
  await settled(page)
  const before = await frames(page)
  await page.waitForTimeout(10_000)
  expect((await frames(page)) - before).toBe(0)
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
