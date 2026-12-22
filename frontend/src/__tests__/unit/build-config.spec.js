import { afterEach, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { loadConfigFromFile, loadEnv } from 'vite'

afterEach(() => vi.unstubAllEnvs())

it('never exposes the updater signing key to the bundle', async () => {
  vi.stubEnv('TAURI_SIGNING_PRIVATE_KEY', 'secret')
  vi.stubEnv('TAURI_PRIVATE_KEY', 'secret')
  vi.stubEnv('TAURI_ENV_PLATFORM', 'windows')

  const { config } = await loadConfigFromFile({ command: 'build', mode: 'production' })
  const exposed = loadEnv('production', process.cwd(), config.envPrefix)

  expect(exposed.TAURI_ENV_PLATFORM).toBe('windows')
  expect(Object.values(exposed)).not.toContain('secret')
})

it('lets the window close after its close handler ran', () => {
  // onCloseRequested ends with window.destroy(), so without this the app cannot be closed
  const { permissions } = JSON.parse(readFileSync('src-tauri/capabilities/default.json', 'utf8'))
  expect(permissions).toContain('core:window:allow-destroy')
})

it('loads no styles or fonts that the CSP blocks', () => {
  expect(readFileSync('src/style.css', 'utf8')).not.toContain('https://')
  // Tauri adds a nonce for an inline <style>, which switches 'unsafe-inline' off
  expect(readFileSync('index.html', 'utf8')).not.toContain('<style')
})
