import { AxeBuilder } from '@axe-core/playwright'
import { type Page, expect, test as base } from '@playwright/test'
import { type ChildProcess, spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const TARGET = join(import.meta.dirname, '../../target/debug')
export const PASSWORD = 'correct horse'

// waits until the output matches all of `wanted`
async function start(program: string, args: string[], env: NodeJS.ProcessEnv, wanted: RegExp[]) {
  const child = spawn(join(TARGET, program), args, { env: { PATH: process.env.PATH, ...env } })
  let output = ''
  const found = await new Promise<string[]>((resolve, reject) => {
    const read = (data: Buffer) => {
      output += data
      const all = wanted.map((one) => one.exec(output)?.[1])
      if (all.every((one) => one !== undefined)) resolve(all as string[])
    }
    child.stdout.on('data', read)
    child.stderr.on('data', read)
    child.on('error', reject)
    child.on('exit', () => reject(new Error(`${program} ended: ${output}`)))
  })
  return { child, found }
}

async function stop(child: ChildProcess) {
  if (child.exitCode !== null || child.signalCode !== null) return
  const gone = new Promise((resolve) => child.once('exit', resolve))
  child.kill('SIGKILL')
  await gone
}

// real blups with a fake docker scene
export class Server {
  url = ''
  private env: NodeJS.ProcessEnv = {}
  private folder = ''
  private docker?: ChildProcess
  private blups?: ChildProcess

  async open(scene: string) {
    this.folder = await mkdtemp(join(tmpdir(), 'blups-e2e-'))
    const { child, found } = await start('examples/fake-docker', [this.folder, scene], {}, [/^(DOCKER_HOST=.*)\n/m])
    this.docker = child
    this.env = Object.fromEntries(found[0].split(' ').map((pair) => pair.split(/=(.*)/s).slice(0, 2)))
    const listening = /listening on (http:\S+)\n/
    const first = await start('blups', [], { ...this.env, BLUPS_LISTEN: '127.0.0.1:0' }, [listening])
    this.blups = first.child
    this.url = first.found[0]
  }

  stopDocker = () => stop(this.docker!)
  stopBlups = () => stop(this.blups!)

  async startBlupsAgain() {
    this.blups = (await start('blups', [], { ...this.env, BLUPS_LISTEN: new URL(this.url).host }, [/listening on (\S+)\n/])).child
  }

  async close() {
    for (const child of [this.blups, this.docker]) if (child) await stop(child)
    await rm(this.folder, { recursive: true, force: true })
  }
}

// the screen reader headline
export const news = (page: Page) => page.locator('[aria-live=polite]')

export async function setUp(page: Page, server: Server) {
  await page.goto(server.url)
  await page.getByLabel('password').fill(PASSWORD)
  await page.getByRole('button', { name: 'set password' }).click()
  await page.locator('canvas').waitFor()
}

export async function expectAccessible(page: Page) {
  const { violations } = await new AxeBuilder({ page }).analyze()
  expect(violations.map(({ id, nodes }) => ({ id, nodes: nodes.map(({ html, failureSummary }) => [html, failureSummary]) }))).toEqual([])
}

// no animation frames for 2s
export const settled = (page: Page) =>
  page.waitForFunction(() => performance.now() - (window as unknown as Counted).lastFrame > 2000, null, {
    // playwright requests frames too otherwise
    polling: 250,
    timeout: 60_000,
  })
export const frames = (page: Page) => page.evaluate(() => (window as unknown as Counted).frames)
type Counted = { frames: number; lastFrame: number }

export const test = base.extend<{ scene: string; server: Server }>({
  scene: ['fine', { option: true }],
  server: async ({ scene }, use) => {
    const server = new Server()
    try {
      await server.open(scene)
      await use(server)
    } finally {
      await server.close()
    }
  },
  // every test: no other hosts, no errors
  page: async ({ page, server }, use) => {
    const elsewhere: string[] = []
    const errors: string[] = []
    page.on('request', (request) => {
      if (new URL(request.url()).origin !== server.url) elsewhere.push(request.url())
    })
    page.on('websocket', (socket) => {
      if (new URL(socket.url()).host !== new URL(server.url).host) elsewhere.push(socket.url())
    })
    page.on('pageerror', (error) => errors.push(error.message))
    page.on('console', (message) => {
      // chromium logs lost connections on its own
      if (message.type() === 'error' && !/ERR_CONNECTION_REFUSED|WebSocket/.test(message.text())) errors.push(message.text())
    })
    await page.addInitScript(() => {
      const counted = window as unknown as Counted
      ;[counted.frames, counted.lastFrame] = [0, 0]
      const real = window.requestAnimationFrame.bind(window)
      window.requestAnimationFrame = (callback) => {
        counted.frames++
        counted.lastFrame = performance.now()
        return real(callback)
      }
    })
    await use(page)
    expect(elsewhere, 'requests to other hosts').toEqual([])
    expect(errors, 'errors in the console').toEqual([])
  },
})
export { expect }
