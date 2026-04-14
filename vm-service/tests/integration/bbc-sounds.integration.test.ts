/**
 * Integration tests for the vm-service against a real running VM.
 *
 * Prerequisites:
 *   - VM is up and reachable
 *   - UK VPN is active in the VM
 *   - Service is running (npm run deploy first)
 *   - VM_SERVICE_URL is set in .env (e.g. http://192.168.x.x:3000)
 *
 * Run with: npm run test:integration
 */
import { describe, it, expect, beforeAll } from 'vitest'
import 'dotenv/config'

const BASE_URL = process.env.VM_SERVICE_URL
if (!BASE_URL) {
  throw new Error('VM_SERVICE_URL must be set to run integration tests (e.g. http://192.168.x.x:3000)')
}

async function post(path: string, body?: object) {
  const headers: Record<string, string> = {}
  let jsonBody: string | undefined
  if (body) {
    headers['Content-Type'] = 'application/json'
    jsonBody = JSON.stringify(body)
  }
  const res = await fetch(`${BASE_URL}${path}`, {
    method: 'POST',
    headers,
    body: jsonBody,
  })
  return { status: res.status, body: await res.json() }
}

async function get(path: string) {
  const res = await fetch(`${BASE_URL}${path}`)
  return { status: res.status, body: await res.json() }
}

// 8.2 — Login
describe('POST /login', () => {
  it('authenticates with BBC ID and saves storage state', async () => {
    const { status, body } = await post('/login')
    expect(status).toBe(200)
    expect(body.ok).toBe(true)
  })
}, { timeout: 30_000 })

// 8.3 — Navigate
describe('POST /navigate', () => {
  it('loads BBC Sounds live radio page behind VPN', async () => {
    const { status, body } = await post('/navigate', { url: 'https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm' })
    expect(status).toBe(200)
    expect(body.url).toContain('bbc.co.uk')
    expect(body.title).toBeTruthy()
  })
}, { timeout: 20_000 })

// 8.4 — Snapshot
describe('POST /snapshot', () => {
  it('returns a11y tree snapshot containing expected BBC Sounds ARIA roles', async () => {
    await post('/navigate', { url: 'https://www.bbc.co.uk/sounds' })
    const { status, body } = await post('/snapshot', { selector: 'main' })
    expect(status).toBe(200)
    expect(body.snapshot).toBeTruthy()
    // BBC Sounds main content should have navigation and headings
    expect(body.snapshot).toMatch(/heading|navigation|button/i)
  })
}, { timeout: 20_000 })

// 8.5 — Action
describe('POST /action', () => {
  it('clicks play button on live radio page', async () => {
    await post('/navigate', { url: 'https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm' })
    const { status, body } = await post('/action', { role: 'button', name: '/Play/i' })
    expect(status).toBe(200)
    expect(body.ok).toBe(true)
  })
}, { timeout: 20_000 })

// 8.6 — Search
describe('POST /search', () => {
  it('returns search results for a known programme', async () => {
    const { status, body } = await post('/search', { query: 'desert island discs' })
    expect(status).toBe(200)
    expect(body.snapshot).toBeTruthy()
    expect(body.snapshot.toLowerCase()).toContain('desert island discs')
  })
}, { timeout: 20_000 })

// 8.7 — Session persistence (manual step — see comment)
describe('Session persistence', () => {
  it.todo('restart service and verify BBC ID session restores from storage state')
})

// 8.8 — CDP (port 9222 binds to localhost on the VM; test via /evaluate as proxy)
describe('CDP connection', () => {
  it('verifies Chromium is reachable via CDP by evaluating JS', async () => {
    const { status, body } = await post('/evaluate', { script: 'navigator.userAgent' })
    expect(status).toBe(200)
    expect(body.result).toContain('Chrome')
  })
}, { timeout: 10_000 })
