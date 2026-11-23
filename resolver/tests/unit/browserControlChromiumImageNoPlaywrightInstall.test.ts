import { describe, it, expect } from 'vitest'
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

// Static inspection of the Chromium image build context (resolver/chromium/).
const CHROMIUM_DIR = join(__dirname, '..', '..', 'chromium')

describe('Chromium image build', () => {
  // spec: browser-control/image-build-does-not-invoke-playwright-install-chromium
  it('never invokes playwright install chromium nor ships a Playwright browser cache', () => {
    const files = readdirSync(CHROMIUM_DIR)
    expect(files).toContain('Containerfile')
    for (const name of files) {
      const text = readFileSync(join(CHROMIUM_DIR, name), 'utf8')
      // THEN: no `playwright install` and no Playwright-bundled binary path.
      expect(text, name).not.toMatch(/playwright\s+install/i)
      expect(text, name).not.toMatch(/ms-playwright/i)
      expect(text, name).not.toMatch(/playwright/i)
    }

    const containerfile = readFileSync(join(CHROMIUM_DIR, 'Containerfile'), 'utf8')
    // AND: nothing can populate ~/.cache/ms-playwright — the only thing copied
    // into the image is the entrypoint, no npm/npx runs, and Chromium comes from apt.
    const copies = containerfile.split('\n').filter((l) => /^\s*(COPY|ADD)\b/.test(l))
    expect(copies).toEqual(['COPY entrypoint.sh /usr/local/bin/radiobox-chromium-entrypoint'])
    expect(containerfile).not.toMatch(/\b(npm|npx|pnpm|yarn|node)\b/)
    expect(containerfile).toMatch(/apt-get install[^\n]*\bchromium\b/)
  })
})
