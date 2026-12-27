import { defineConfig } from '@playwright/test'

export default defineConfig({
  testDir: 'e2e',
  fullyParallel: true,
  // each test has its own server and mostly waits
  workers: process.env.CI ? 2 : 4,
  forbidOnly: !!process.env.CI,
  // "slow" needs over a minute, more on small machines
  timeout: 300_000,
  expect: { timeout: 10_000 },
  use: { viewport: { width: 1360, height: 860 }, trace: 'retain-on-failure' },
})
