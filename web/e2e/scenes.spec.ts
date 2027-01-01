import { expect, expectAccessible, news, PASSWORD, setUp, settled, test } from './jar.ts'

// expected headline and the project to open
const SCENES: Record<string, [headline: RegExp, open: string | null]> = {
  // slowest one first
  slow: [/^discourse is responding slowly and using more ram than usual\.$/, 'discourse'],
  fine: [/^no problems detected\.$/, 'discourse'],
  full: [/discourse/, 'discourse'],
  down: [/^discord-bot crashed/, 'discord-bot'],
  empty: [/./, null],
  forty: [/^no problems detected\.$/, 'app-20'],
  'odd-names': [/^no problems detected\.$/, 'my forum/über 🫙'],
  'no-memory': [/./, 'discourse'],
}

for (const [scene, [headline, open]] of Object.entries(SCENES)) {
  test.describe(scene, () => {
    test.use({ scene })

    test('on a big screen and on a phone', async ({ page, server }, info) => {
      await setUp(page, server)
      await expect(news(page)).toHaveText(headline, { timeout: 120_000 })
      if (open) {
        await page.getByRole('button', { name: open }).first().click()
        await expect(page.getByRole('region', { name: open })).toBeVisible()
        await expect(page.getByRole('log')).toHaveAttribute('aria-busy', 'false')
      }
      if (scene === 'no-memory') await expect(page.getByText('memory accounting is off on this machine')).toBeVisible()
      await settled(page)

      for (const width of [1360, 390]) {
        await test.step(`${width} px wide`, async () => {
          await page.setViewportSize({ width, height: 860 })
          await settled(page)
          await page.screenshot({ path: info.outputPath(`${width}.png`), fullPage: true })
          const size = await page.evaluate(() => [document.documentElement.scrollWidth, document.documentElement.scrollHeight])
          expect(size[0]).toBeLessThanOrEqual(width)
          if (width === 1360) expect(size[1], 'the page itself does not scroll').toBe(860)
          await expectAccessible(page)
          if (!open) return
          for (const name of ['alerts', 'settings']) {
            const more = page.getByRole('button', { name: 'more' })
            await more.click()
            const item = page.getByRole('button', { name: new RegExp(`^${name}`) })
            await expect(item).toBeInViewport({ ratio: 1 })
            const [button, menu] = [(await more.boundingBox())!, (await item.boundingBox())!]
            expect(Math.abs(menu.y - (button.y + button.height)), 'the menu is at its button').toBeLessThan(200)
            await expectAccessible(page)
            await page.screenshot({ path: info.outputPath(`${width}-menu.png`) })
            await item.click()
            await expect(page.getByRole('dialog')).toBeInViewport({ ratio: 1 })
            await expectAccessible(page)
            expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width)
            await page.screenshot({ path: info.outputPath(`${width}-${name}.png`) })
            await page.keyboard.press('Escape')
            await expect(page.getByRole('dialog')).toHaveCount(0)
            await expect(more, 'the focus is back').toBeFocused()
          }
        })
      }
    })
  })
}

for (const theme of ['butter', 'sky', 'stone', 'pink', 'night']) {
  test(`settings in ${theme}`, async ({ page, server }, info) => {
    await setUp(page, server)
    await page.getByRole('button', { name: /^discourse/ }).waitFor()
    for (const width of [1360, 390]) {
      await page.setViewportSize({ width, height: 860 })
      const menu = page.getByRole('button', { name: 'menu' })
      await menu.click()
      await expectAccessible(page)
      await page.getByRole('button', { name: 'settings' }).click()
      await page.getByRole('radio', { name: theme }).check()
      await expect(page.getByRole('dialog')).toBeInViewport({ ratio: 1 })
      await expectAccessible(page)
      await page.screenshot({ path: info.outputPath(`${theme}-${width}-settings.png`) })
      await page.keyboard.press('Escape')
      await expect(menu, 'the focus is back').toBeFocused()
      await page.getByRole('button', { name: /^discourse/ }).click()
      await expect(page.getByRole('log')).toHaveAttribute('aria-busy', 'false')
      await settled(page)
      await expectAccessible(page)
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width)
      await page.screenshot({ path: info.outputPath(`${theme}-${width}.png`) })
      await page.getByRole('button', { name: 'back', exact: true }).click()
    }
    await page.reload()
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme)
    await page.getByRole('button', { name: 'menu' }).click()
    await page.getByRole('button', { name: 'sign out' }).click()
    await expect(page.getByLabel('password')).toBeFocused()
    await expectAccessible(page)
    await page.screenshot({ path: info.outputPath(`${theme}-login.png`) })
    await page.getByLabel('password').fill(PASSWORD)
    await page.getByRole('button', { name: 'sign in' }).click()
    await page.locator('canvas').waitFor()
  })
}

test('setup and login', async ({ page, server, browser }) => {
  await page.goto(server.url)
  await page.getByRole('button', { name: 'set password' }).waitFor()
  await expectAccessible(page)
  await page.setViewportSize({ width: 1280, height: 640 })
  expect(await page.evaluate(() => document.documentElement.scrollHeight)).toBeLessThanOrEqual(640)
  await page.setViewportSize({ width: 1360, height: 860 })
  await setUp(page, server)

  const other = await (await browser.newContext({ viewport: { width: 390, height: 844 } })).newPage()
  await other.goto(server.url)
  await other.getByLabel('password').fill('not the password')
  await other.getByRole('button', { name: 'sign in' }).click()
  await other.getByRole('alert').waitFor()
  await expectAccessible(other)
  expect(await other.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390)
  await other.setViewportSize({ width: 1280, height: 640 })
  expect(await other.evaluate(() => document.documentElement.scrollHeight)).toBeLessThanOrEqual(640)
  await other.setViewportSize({ width: 390, height: 844 })
  await other.getByLabel('password').fill(PASSWORD)
  await other.getByRole('button', { name: 'sign in' }).click()
  await expect(news(other)).toHaveText("no problems detected.")
  await other.context().close()
})
