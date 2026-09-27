/**
 * Ratchet: test back doors and playback.js importers may only go DOWN.
 *
 * Issue: .scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md
 *
 * Rule: the counts below may go down, never up. When you remove a
 * `__*ForTest(s)` seam or a `playback.js` importer, lower the matching
 * PINNED_* constant in the same commit so the ratchet stays tight.
 *
 * Definitions (over resolver/src/**\/*.ts):
 *  - seam: an exported const/let/var/function/class whose name matches
 *    /^__\w+ForTests?$/
 *  - importer: a module with a static `from '...'`, bare `import '...'` or
 *    dynamic `import('...')` whose specifier is './playback.js' or ends in
 *    '/playback.js' (comments mentioning playback.js do not count)
 */
import { describe, it, expect } from 'vitest'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'

const PINNED_TEST_SEAMS = 24
const PINNED_PLAYBACK_IMPORTERS = 16

const RESOLVER_ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const SRC = join(RESOLVER_ROOT, 'src')

function walk(dir: string): string[] {
  const out: string[] = []
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) out.push(...walk(p))
    else if (p.endsWith('.ts') && !p.endsWith('.d.ts')) out.push(p)
  }
  return out
}

const SEAM_RE = /^export\s+(?:async\s+)?(?:const|let|var|function\*?|class)\s+(__\w+ForTests?)\b/gm
const IMPORT_RE = /(?:\bfrom\s*|^\s*import\s+|\bimport\s*\(\s*)['"]([^'"]+)['"]/gm

const files = walk(SRC).sort()
const seams: string[] = []
const importers: string[] = []
for (const f of files) {
  const text = readFileSync(f, 'utf8')
  const rel = relative(RESOLVER_ROOT, f)
  for (const m of text.matchAll(SEAM_RE)) seams.push(`${rel}:${m[1]}`)
  for (const m of text.matchAll(IMPORT_RE)) {
    const spec = m[1]
    if (spec === './playback.js' || spec.endsWith('/playback.js')) {
      importers.push(rel)
      break
    }
  }
}

function ratchet(kind: string, found: string[], pinned: number, name: string): void {
  const list = found.join('\n  ')
  if (found.length > pinned) {
    expect.fail(
      `a new ${kind} was added — refactor it out (see 07): found ${found.length}, pinned ${pinned}\n  ${list}`,
    )
  }
  if (found.length < pinned) {
    expect.fail(
      `${kind}s were removed — lower ${name} to ${found.length} in this commit so the ratchet stays tight\n  ${list}`,
    )
  }
}

describe('playback seam ratchet (07)', () => {
  it('__*ForTest(s) exports in src may only go down', () => {
    ratchet('test seam', seams, PINNED_TEST_SEAMS, 'PINNED_TEST_SEAMS')
  })
  it('playback.js importers in src may only go down', () => {
    ratchet('playback.js importer', importers, PINNED_PLAYBACK_IMPORTERS, 'PINNED_PLAYBACK_IMPORTERS')
  })
})
