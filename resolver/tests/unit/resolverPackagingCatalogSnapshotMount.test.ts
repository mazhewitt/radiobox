/**
 * resolver-packaging: the catalog snapshot is bind-mounted from the host so it
 * survives the unit's per-start `podman rm -f`, and the host file is seeded
 * empty so a virgin host reports an honest `source: empty`.
 *
 * The deployment is read from the real Ansible sources, not restated here:
 * - the `Volume=` lines of the resolver Quadlet template (host:container),
 * - the RADIOBOX_CATALOG_SNAPSHOT_PATH default in resolver.env.j2,
 * - the env_rendering task that seeds the host snapshot file,
 * - radiobox_lib_dir from group_vars/all.yml.
 *
 * Each resolver start is modelled as a container: a path the container writes
 * lands on the host file when a `Volume=` line mounts it, and otherwise in that
 * start's own writable layer, which the next start's `podman rm -f` discards.
 */
import Fastify from 'fastify'
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { readFileSync, writeFileSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { CatalogRefresher } from '../../src/catalog/refresher.js'
import type { Logger } from '../../src/catalog/directory.js'
import { setCatalogCache } from '../../src/mergedSearch.js'
import { registerCatalogMatchRoute } from '../../src/catalogMatchRoute.js'

const REPO_ROOT = join(__dirname, '..', '..', '..')
const ANSIBLE = join(REPO_ROOT, 'deploy', 'ansible')
const QUADLET = join(ANSIBLE, 'roles/quadlet_install/templates/radiobox-resolver.container.j2')
const RESOLVER_ENV = join(ANSIBLE, 'roles/env_rendering/templates/resolver.env.j2')
const ENV_TASKS = join(ANSIBLE, 'roles/env_rendering/tasks/main.yml')
const GROUP_VARS = join(ANSIBLE, 'inventory/group_vars/all.yml')

const FIXTURE_RAW = readFileSync(join(__dirname, 'fixtures', 'podcasts-directory.json'), 'utf8')
const FIXTURE_ENTRIES = 17
const ENV_VAR = 'RADIOBOX_CATALOG_SNAPSHOT_PATH'

/** host path → container path, from every `Volume=/host:/container[:opts]` bind line. */
function quadletBindMounts(): Map<string, string> {
  const mounts = new Map<string, string>()
  for (const m of readFileSync(QUADLET, 'utf8').matchAll(/^Volume=(\/[^:\s]+):(\/[^:\s]+)/gm)) {
    mounts.set(m[2], m[1])
  }
  return mounts
}

/** The container-side snapshot path the resolver is told to use. */
function envSnapshotPath(): string {
  const re = new RegExp(`^${ENV_VAR}=\\{\\{ \\w+ \\| default\\('([^']+)'\\) \\}\\}$`, 'm')
  const m = readFileSync(RESOLVER_ENV, 'utf8').match(re)
  if (!m) throw new Error(`${ENV_VAR} default not found in resolver.env.j2`)
  return m[1]
}

function radioboxLibDir(): string {
  const m = readFileSync(GROUP_VARS, 'utf8').match(/^radiobox_lib_dir:\s*"([^"]+)"\s*$/m)
  if (!m) throw new Error('radiobox_lib_dir not found in group_vars/all.yml')
  return m[1]
}

/** A YAML flow scalar as Ansible reads it: '' quoting, "" quoting, or plain. */
function yamlScalar(raw: string): string {
  const s = raw.trim()
  if (s.startsWith("'")) return s.slice(1, -1).replace(/''/g, "'")
  if (s.startsWith('"')) return JSON.parse(s) as string
  return s
}

/** dest + content of the provisioning task that seeds the host catalog snapshot. */
function seedTask(): { dest: string; content: string } {
  const tasks = readFileSync(ENV_TASKS, 'utf8').split(/^- name: /m)
  const task = tasks.find(
    (t) => t.includes('ansible.builtin.copy:') && /dest: "[^"]*\/catalog-snapshot\.json"/.test(t),
  )
  if (!task) throw new Error('catalog snapshot seed task not found in env_rendering')
  const dest = task.match(/^\s+dest: "([^"]+)"\s*$/m)![1].replace('{{ radiobox_lib_dir }}', radioboxLibDir())
  const content = task.match(/^\s+content: (.*)$/m)
  if (!content) throw new Error('seed task has no content:')
  return { dest, content: yamlScalar(content[1]) }
}

let hostRoot: string
let layers: string[]

beforeEach(() => {
  hostRoot = mkdtempSync('/tmp/resolver-packaging-snapshot-host-')
  layers = []
})

afterEach(() => {
  vi.unstubAllEnvs()
  setCatalogCache(new Map())
  rmSync(hostRoot, { recursive: true, force: true })
  for (const layer of layers) rmSync(layer, { recursive: true, force: true })
})

function onHost(hostPath: string): string {
  return join(hostRoot, hostPath)
}

/**
 * One container start: a fresh writable layer (the previous one is gone, as
 * `podman rm -f` leaves it), the env file's snapshot path, and that path
 * resolved through the Quadlet's bind mounts.
 */
function startContainer(fetchImpl: typeof fetch, logger: Logger = { warn: vi.fn(), info: vi.fn() }): CatalogRefresher {
  const layer = mkdtempSync('/tmp/resolver-packaging-snapshot-layer-')
  layers.push(layer)
  const inContainer = envSnapshotPath()
  const hostPath = quadletBindMounts().get(inContainer)
  const resolved = hostPath === undefined ? join(layer, inContainer) : onHost(hostPath)
  mkdirSync(dirname(resolved), { recursive: true })
  vi.stubEnv(ENV_VAR, resolved)
  return new CatalogRefresher(logger, { fetchImpl, url: 'http://test.invalid' })
}

function unreachable() {
  return vi.fn().mockRejectedValue(new TypeError('fetch failed: getaddrinfo ENOTFOUND www.bbc.co.uk'))
}

/** Provisioning: the seed task writes its content to its dest on the host. */
function provisionHost(): void {
  const seed = seedTask()
  mkdirSync(dirname(onHost(seed.dest)), { recursive: true })
  writeFileSync(onHost(seed.dest), seed.content)
}

describe('resolver catalog snapshot host mount', () => {
  // spec: resolver-packaging/catalog-snapshot-survives-a-restart-with-the-directory-unreachable
  it('a restart with bbc.co.uk unreachable loads the full prior catalog through the mount and serves search', async () => {
    provisionHost()

    // Prior start: the directory fetch succeeds and the snapshot is written.
    const first = startContainer(
      vi.fn().mockResolvedValueOnce(new Response(FIXTURE_RAW, { status: 200 })) as unknown as typeof fetch,
    )
    await first.warm()
    expect(first.getSource()).toBe('network')
    expect(first.entries().size).toBe(FIXTURE_ENTRIES)

    // Restart: a new container (fresh writable layer), directory unreachable.
    const fetchImpl = unreachable()
    const logger = { warn: vi.fn(), info: vi.fn() }
    const restarted = startContainer(fetchImpl as unknown as typeof fetch, logger)
    await restarted.warm()

    expect(fetchImpl).toHaveBeenCalled()
    expect(logger.info).toHaveBeenCalledWith(`catalog loaded: ${FIXTURE_ENTRIES} entries (source: snapshot)`)
    expect(restarted.getSource()).toBe('snapshot')

    // Search is served from the restored catalog, as index.ts wires it.
    setCatalogCache(restarted.entries())
    const app = Fastify()
    registerCatalogMatchRoute(app)
    await app.ready()
    const res = await app.inject({ method: 'GET', url: '/catalog/match?q=in%20our%20time' })
    await app.close()

    expect(res.statusCode).toBe(200)
    expect(res.json()).toMatchObject({ title: 'In Our Time', source: 'directory' })
  })

  // spec: resolver-packaging/virgin-host-reports-an-honest-empty-catalog
  it('a freshly provisioned host with only the seeded snapshot reports source empty, not snapshot', async () => {
    provisionHost()
    // The seeded host file is the one the container's snapshot path is mounted from.
    expect(quadletBindMounts().get(envSnapshotPath())).toBe(seedTask().dest)

    const logger = { warn: vi.fn(), info: vi.fn() }
    const refresher = startContainer(unreachable() as unknown as typeof fetch, logger)
    await refresher.warm()

    expect(logger.info).toHaveBeenCalledWith('catalog loaded: 0 entries (source: empty)')
    expect(logger.info).not.toHaveBeenCalledWith(expect.stringContaining('source: snapshot'))
    expect(refresher.getSource()).toBe('empty')
  })
})
