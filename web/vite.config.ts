import { svelte } from '@sveltejs/vite-plugin-svelte'
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  plugins: [tailwindcss(), svelte()],
  // the csp blocks data: urls
  build: { assetsInlineLimit: 0 },
  server: { proxy: { '/api': { target: 'http://127.0.0.1:7700', ws: true } } },
  resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
  // physics tests are slow on small machines
  test: { environment: 'jsdom', include: ['src/**/*.test.ts'], testTimeout: 30_000 },
})
