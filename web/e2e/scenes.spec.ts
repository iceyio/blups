import { expect, expectAccessible, PASSWORD, setUp, settled, test } from './jar.ts'

// expected headline and the project to open
const SCENES: Record<string, [headline: RegExp, open: string | null]> = {
  // slowest one first
  slow: [/^discourse is sleepy, and it's been eating\.$/, 'discourse'],
  fine: [/^everyone's comfy\.$/, 'discourse'],
  full: [/discourse/, 'discourse'],
  down: [/^discord-bot (just )?fell over/, 'discord-bot'],
  empty: [/./, null],
  forty: [/^everyone's comfy\.$/, 'app-20'],
  'odd-names': [/^everyone's comfy\.$/, 'my forum/über 🫙'],
  'no-memory': [/./, 'discourse'],
}

for (const [scene, [headline, open]] of Object.entries(SCENES)) {
  test.describe(scene, () => {
    test.use({ scene })

    test('on a big screen and on a phone', async ({ page, server }, info) => {
      await setUp(page, server)
      await expect(page.getByRole('heading', { level: 1 })).toHaveText(headline, { timeout: 120_000 })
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
          for (const tab of ['trouble', 'settings', 'logs']) {
            await page.getByRole('tab', { name: tab }).click()
            await expectAccessible(page)
            expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width)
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
      await page.getByRole('button', { name: 'all projects' }).click()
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
  await page.getByText('choose a password.').waitFor()
  await expectAccessible(page)
  await setUp(page, server)

  const other = await (await browser.newContext({ viewport: { width: 390, height: 844 } })).newPage()
  await other.goto(server.url)
  await other.getByLabel('password').fill('not the password')
  await other.getByRole('button', { name: 'sign in' }).click()
  await other.getByRole('alert').waitFor()
  await expectAccessible(other)
  expect(await other.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390)
  await other.getByLabel('password').fill(PASSWORD)
  await other.getByRole('button', { name: 'sign in' }).click()
  await expect(other.getByRole('heading', { level: 1 })).toHaveText("everyone's comfy.")
  await other.context().close()
})
