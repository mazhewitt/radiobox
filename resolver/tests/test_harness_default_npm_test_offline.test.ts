import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { delimiter, join, relative, resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

const RESOLVER_DIR = resolve(__dirname, '..')
const THIS_FILE = relative(RESOLVER_DIR, __filename)

type Scripts = Record<string, string>

function packageScripts(): Scripts {
  const pkg = JSON.parse(readFileSync(join(RESOLVER_DIR, 'package.json'), 'utf8'))
  return pkg.scripts as Scripts
}

// Follow `npm run <x>` chains so the leaf vitest invocations of `npm test` are visible.
function expandScript(scripts: Scripts, name: string, seen: string[] = []): string[] {
  const body = scripts[name]
  if (body === undefined) throw new Error(`no npm script named ${name}`)
  if (seen.includes(name)) throw new Error(`npm script cycle at ${name}`)
  const commands: string[] = []
  for (const part of body.split('&&').map((p) => p.trim())) {
    const nested = part.match(/^npm run ([\w:-]+)$/)
    if (nested) commands.push(...expandScript(scripts, nested[1], [...seen, name]))
    else commands.push(part)
  }
  return commands
}

function vitestPathArgs(command: string): string[] {
  const words = command.split(/\s+/)
  const at = words.indexOf('vitest')
  expect(words[at + 1]).toBe('run')
  return words.slice(at + 2).filter((w) => !w.startsWith('-'))
}

const GATED_FILES = [
  'tests/integration/resolver.integration.test.ts',
  'tests/integration/bbc-sounds.integration.test.ts',
  'tests/integration/podcast.integration.test.ts',
]

function offlineEnv(): NodeJS.ProcessEnv {
  const env = { ...process.env }
  delete env.RADIOBOX_LIVE_INTEGRATION
  delete env.VITEST
  delete env.VITEST_WORKER_ID
  delete env.VITEST_POOL_ID
  // Nothing listens here: a test that tried to reach a resolver would fail.
  env.RESOLVER_URL = 'http://127.0.0.1:9'
  return env
}

// Preloaded into every node process of the run (vitest's forks inherit NODE_OPTIONS): any
// connection or DNS lookup beyond loopback fails as if the network were down, so a test that
// needed the network, a VM, a VPN or a BBC session fails the run. Attempts are recorded only to
// make such a failure readable.
const NETWORK_GUARD = `
const fs = require('node:fs')
const net = require('node:net')
const dns = require('node:dns')
const LOG = process.env.OFFLINE_GUARD_LOG
const LOOPBACK = new Set(['localhost', '127.0.0.1', '::1', '::ffff:127.0.0.1', '0.0.0.0', '::'])
function record(what) { fs.appendFileSync(LOG, what + '\\n') }
function blocked(what) {
  const err = new Error('offline guard: ' + what)
  err.code = 'ENETUNREACH'
  return err
}
const connect = net.Socket.prototype.connect
net.Socket.prototype.connect = function (...args) {
  const first = args[0]
  const options = first !== null && typeof first === 'object' ? (Array.isArray(first) ? first[0] : first) : null
  const path = options ? options.path : typeof first === 'string' && isNaN(Number(first)) ? first : undefined
  const host = options ? options.host : typeof args[1] === 'string' ? args[1] : undefined
  if (path === undefined && host !== undefined && !LOOPBACK.has(host)) {
    record('connect ' + host)
    process.nextTick(() => this.destroy(blocked('connect ' + host)))
    return this
  }
  return connect.apply(this, args)
}
const lookup = dns.lookup
dns.lookup = function (hostname, ...rest) {
  if (LOOPBACK.has(hostname)) return lookup.call(this, hostname, ...rest)
  record('lookup ' + hostname)
  const callback = rest[rest.length - 1]
  process.nextTick(() => callback(blocked('lookup ' + hostname)))
}
const promiseLookup = dns.promises.lookup
dns.promises.lookup = async function (hostname, ...rest) {
  if (LOOPBACK.has(hostname)) return promiseLookup.call(this, hostname, ...rest)
  record('lookup ' + hostname)
  throw blocked('lookup ' + hostname)
}
`

// The leaf commands `npm test` runs, each as `sh -c` from resolver/ with node_modules/.bin on
// PATH (what npm itself does). This file is excluded so the run does not recurse into itself.
function runNpmTestLeavesOffline(dir: string): { failures: string[]; network: string } {
  const guard = join(dir, 'offline-guard.cjs')
  const log = join(dir, 'network.log')
  const browsers = join(dir, 'no-browsers')
  mkdirSync(browsers)
  writeFileSync(guard, NETWORK_GUARD)
  writeFileSync(log, '')
  const env = offlineEnv()
  env.PATH = [join(RESOLVER_DIR, 'node_modules', '.bin'), env.PATH].join(delimiter)
  env.NODE_OPTIONS = [env.NODE_OPTIONS, `--require ${guard}`].filter(Boolean).join(' ')
  env.OFFLINE_GUARD_LOG = log
  // No Chromium: Playwright looks only in an empty browsers directory.
  env.PLAYWRIGHT_BROWSERS_PATH = browsers
  for (const proxy of ['HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy']) env[proxy] = 'http://127.0.0.1:9'
  const failures: string[] = []
  for (const command of expandScript(packageScripts(), 'test')) {
    const leaf = /\bvitest\b/.test(command) ? `${command} --exclude ${THIS_FILE}` : command
    const run = spawnSync('sh', ['-c', leaf], { cwd: RESOLVER_DIR, env, encoding: 'utf8', timeout: 400_000 })
    if (run.status !== 0) failures.push(`${leaf} exited ${run.status}\n${run.stdout}\n${run.stderr}`.slice(-4000))
  }
  return { failures, network: readFileSync(log, 'utf8') }
}

describe('resolver default test command is offline', () => {
  // spec: test-harness/resolver-default-test-command-is-offline
  it('npm test runs only offline unit, component and contract paths, never tests/integration', () => {
    const scripts = packageScripts()
    const commands = expandScript(scripts, 'test')
    const vitestCommands = commands.filter((c) => /\bvitest\b/.test(c))
    expect(vitestCommands.length).toBeGreaterThan(0)
    const paths = vitestCommands.flatMap(vitestPathArgs)
    // Every vitest invocation names its paths: a bare `vitest run` would pick up tests/integration.
    for (const command of vitestCommands) expect(vitestPathArgs(command).length).toBeGreaterThan(0)
    expect(paths).toEqual(expect.arrayContaining(['tests/unit', 'tests/*.test.ts', 'tests/tiers', 'tests/contract']))
    for (const path of paths) expect(path.startsWith('tests/integration')).toBe(false)
    for (const command of commands) expect(command).not.toMatch(/RADIOBOX_LIVE_INTEGRATION/)
  })

  // spec: test-harness/resolver-default-test-command-is-offline
  it('npm test exits 0 with no network, resolver or Chromium reachable', () => {
    const dir = mkdtempSync(join(tmpdir(), 'resolver-offline-npm-test-'))
    try {
      const { failures, network } = runNpmTestLeavesOffline(dir)
      expect(failures, `network attempts:\n${network}`).toEqual([])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  }, 900_000)

  for (const file of GATED_FILES) {
    // spec: test-harness/resolver-default-test-command-is-offline
    it(`${file} is skipped and exits 0 without RADIOBOX_LIVE_INTEGRATION=1 or a running resolver`, () => {
      const out = mkdtempSync(join(tmpdir(), 'resolver-offline-gate-'))
      try {
        const report = join(out, 'report.json')
        const run = spawnSync(
          join(RESOLVER_DIR, 'node_modules', '.bin', 'vitest'),
          ['run', file, '--reporter=json', `--outputFile=${report}`],
          { cwd: RESOLVER_DIR, env: offlineEnv(), encoding: 'utf8', timeout: 120_000 },
        )
        expect(run.status, run.stderr).toBe(0)
        const result = JSON.parse(readFileSync(report, 'utf8'))
        expect(result.numTotalTests).toBeGreaterThan(0)
        expect(result.numPassedTests).toBe(0)
        expect(result.numFailedTests).toBe(0)
        expect(result.numPendingTests + (result.numTodoTests ?? 0)).toBe(result.numTotalTests)
      } finally {
        rmSync(out, { recursive: true, force: true })
      }
    }, 150_000)
  }
})
