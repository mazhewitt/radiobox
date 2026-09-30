/**
 * Fake mpv: a scriptable stand-in for the mpv child process that serves
 * mpv's newline-delimited JSON IPC on a REAL unix socket, so playback tests
 * drive the resolver's real transport (connectIpc, the framing buffer, the
 * pending-command ledger, the command timeouts) through the public surface.
 *
 * Programme: .scratch/architecture-debt-survey/07-resolver-playback-distributed-god-object.md
 * ("Step 1 — test harness"; "Test surface: a fake mpv"). This file is shared by
 * every playback-behaviour suite; keep its API backwards compatible.
 *
 * ── Wiring (per test file) ──────────────────────────────────────────────────
 *
 *   vi.mock('node:child_process', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockChildProcess(orig)))
 *   vi.mock('node:timers/promises', (orig) => import('../../support/fakeMpv.js').then((m) => m.mockTimersPromises(orig)))
 *   import { fakeMpv, useFakeClock, advance, drive, flushIo } from '../../support/fakeMpv.js'
 *   import { initAudioOut, initMpvIpcSocketPath, ... } from '../../../src/playback.js'
 *
 *   beforeAll(() => { initAudioOut('alsa'); initMpvIpcSocketPath(fakeMpv.socketPath) })
 *   afterEach(async () => { await drive(stopPlayback()); vi.useRealTimers(); fakeMpv.reset() })
 *
 * - `mockChildProcess(importOriginal, overrides?)` returns the real module with
 *   `spawn('mpv', …)` answered by a {@link FakeMpvChild}. Every other spawn,
 *   and every `exec` / `execFile`, is recorded (`fakeMpv.otherSpawns`,
 *   `fakeMpv.execCalls`) and fails like a missing binary, so no real process
 *   ever runs. Pass `overrides` (e.g. `{ exec }`) to script those.
 * - `mockTimersPromises(importOriginal)` makes `node:timers/promises`
 *   `setTimeout` (the resolver's respawn settle delays) go through the global
 *   `setTimeout`, so it follows `vi.useFakeTimers`. Without it those delays
 *   stay real even under a fake clock (the builtin's named export is not
 *   patched by vitest). Harmless under real timers.
 * - `fakeMpv.socketPath` is a fresh temp path per test file (vitest runs files
 *   in parallel). The fake refuses to serve the production default
 *   `/tmp/mpv-ipc.sock`, so a missing `initMpvIpcSocketPath` fails loudly.
 *
 * ── The harness: `fakeMpv` ───────────────────────────────────────────────────
 *
 * - `children` every child spawned so far, in order (respawns append);
 *   `latest()` the newest (throws if none); `waitForChild(n)` resolves once
 *   `n` children exist (real-time wait, with a timeout).
 * - `defaults(opts)` merge {@link FakeMpvOptions} for FUTURE spawns;
 *   `onSpawn(fn)` runs `fn(child)` synchronously inside every future spawn,
 *   before it listens (per-child scripting, e.g. only the 2nd child crashes).
 * - `reset()` for afterEach: exits any child still alive (SIGKILL-style,
 *   emitting 'exit'), removes a stale socket file, clears children, defaults,
 *   onSpawn hooks and the exec/spawn records. Call it after `stopPlayback()`.
 * - `leaveStaleSocket()` puts a dead socket inode at `socketPath` (connect
 *   gives ECONNREFUSED), like one left behind by a SIGKILLed mpv.
 *
 * ── A child: {@link FakeMpvChild} (ChildProcess-shaped) ─────────────────────
 *
 * Process: `pid` (a fake pid no real process can have), `args`, `url` (last
 * arg), `arg('--start')` (value of the last `--start=…`, or `true` for a bare
 * flag, `undefined` if absent), `hasArg('--pause')`, `exitCode`,
 * `signalCode`, `signals` (every signal received, in order), `exited`.
 * - `kill(sig)`: SIGTERM exits the child (unless `ignoreSigterm`); SIGKILL
 *   does too (unless `unkillable`). Exit is asynchronous, as with a real
 *   process. `process.kill` on a fake pid is routed here, so the resolver's
 *   SIGKILL-after-grace works.
 * - `exit(code = 0, signal = null)`: die now, e.g. a crash with a code:
 *   closes the IPC server and connections, sets exitCode/signalCode, emits
 *   'exit' (code, signal) synchronously, then 'close'. mpv leaves its socket
 *   file behind (a stale inode), unless `unlinkSocketOnExit`.
 * - `stdout` / `stderr`: PassThrough streams; write lines to fake mpv logs.
 * - `emitError(err)`: emit 'error' as a failed spawn does.
 *
 * IPC server: `socketPath` (from `--input-ipc-server=`), `listen()` (only
 * needed with `listen: 'manual'`; unlinks a stale path first, like mpv),
 * `listening`, `connected`, `connections` (count accepted so far).
 * - `commands`: every JSON command received, parsed, in arrival order,
 *   including `request_id`. `sent(name)` those whose `command[0] === name`;
 *   `waitForCommand(match, { from })` resolves with the first matching command
 *   at index >= from (default 0), now or later (real-time wait, timeout).
 * - `properties`: the `get_property` table. Seeded with `pause` (true iff the
 *   args carry `--pause` / `--pause=yes`) and `volume` (from `--volume=`, else
 *   100), then `opts.properties`. Missing/undefined → mpv's
 *   `{ request_id, error: "property unavailable" }`; else
 *   `{ request_id, error: "success", data }`.
 * - Default command handling: `get_property` from the table;
 *   `set_property` writes the table, replies success, then emits a
 *   property-change if the property is observed and the value changed (as mpv
 *   does for `pause`); `observe_property` registers the id, replies success,
 *   then emits the property's current value if it has one (as mpv does);
 *   `quit` replies and exits 0; anything else replies success.
 * - `respond(match, fn, { once })`: custom handling. `fn(cmd, child)` returns
 *   a reply body that replaces the default one (`{ data }` → success with that
 *   data, `{ error }`; request_id is added; the command's default side
 *   effects still apply), `undefined`
 *   (use the default), `DROP` (never processed, never answered), or a Promise
 *   of those (processed when it resolves). Newest responder wins.
 * - `hold(match)`: one-shot deferral of the next matching command:
 *   `received` (Promise of the command), `release(reply?)` processes it then
 *   (a late reply; `reply` overrides the body), `drop()` never answers it. A
 *   held/dropped command is recorded but has no side effects until released.
 * - Events: `emitProperty(name, data)` (updates the table and sends
 *   `{ event: "property-change", id, name, data }`; throws if the resolver has
 *   not observed `name`, e.g. IPC never connected), `setProperty(name, v)`
 *   (table only), `play()` (idle-active=false: mpv started playing),
 *   `tickPlaybackTime(dt)` (advance playback-time and time-pos by dt and emit
 *   playback-time; call repeatedly for healthy playback, stop for a stall),
 *   `emitEvent(obj)` (any JSON line), `writeRaw(chunk)` (raw bytes, e.g. half
 *   a frame), `observedId(name)`.
 *
 * {@link FakeMpvOptions}: `listen` ('immediate' default: the socket exists
 * when spawn returns | 'manual': call `listen()`), `autoPlay` (report
 * idle-active=false as soon as it is observed, i.e. every spawn reaches
 * `playing`), `ignoreSigterm`, `unkillable` (wedged in uninterruptible sleep,
 * e.g. on a hung audio device: signals are recorded but none ends it, not
 * even SIGKILL; only `exit()` does), `unlinkSocketOnExit`, `spawnError` (e.g.
 * 'ENOENT': emit 'error' instead of starting), `properties`.
 *
 * ── Clocks ───────────────────────────────────────────────────────────────────
 *
 * Socket I/O is real, so faking setImmediate/nextTick would starve it.
 * `useFakeClock()` fakes only setTimeout/setInterval/Date (and, with
 * `mockTimersPromises`, the settle delays): connect retries, command
 * timeouts, the spawn timer, the watchdog tick and backoff are all
 * controllable while I/O keeps flowing.
 * - `flushIo()`: yield to the real event loop until the fake mpv sees no
 *   further IPC traffic (a command/reply exchange settles).
 * - `advance(ms, { stepMs = 10 })`: move the fake clock forward in steps,
 *   flushing I/O between steps, so timer → IPC → timer chains interleave as
 *   they would in real time. Use a larger step for long spans.
 * - `drive(promise, { stepMs, maxMs })`: await a promise; under a fake clock
 *   advance it (in steps, flushing I/O) until the promise settles, failing
 *   after maxMs of fake time. Under real timers it just awaits.
 * - `advanceUntil(pred, { stepMs, maxMs })`: advance until `pred()` holds.
 * - `waitUntil(pred, { timeoutMs })`: real-time poll (no clock movement).
 */

import { EventEmitter } from 'node:events'
import { createServer, type Server, type Socket } from 'node:net'
import { PassThrough } from 'node:stream'
import { existsSync, mkdtempSync, renameSync, rmSync, unlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { vi } from 'vitest'

// Captured before any test can fake them: the harness's own waits must run on
// the real event loop even while the resolver runs on a fake clock.
const realSetImmediate = globalThis.setImmediate
const realSetTimeout = globalThis.setTimeout
const realClearTimeout = globalThis.clearTimeout

const PRODUCTION_SOCKET_PATH = '/tmp/mpv-ipc.sock'
const DEFAULT_WAIT_MS = 2_000

// ── Types ────────────────────────────────────────────────────────────────────

export interface MpvCommand {
  command?: unknown[]
  request_id?: number
  [key: string]: unknown
}

export interface MpvReplyBody {
  error?: string
  data?: unknown
  [key: string]: unknown
}

/** Returned by a responder: this command is never processed nor answered. */
export const DROP: unique symbol = Symbol('fakeMpv.DROP')

type ResponderResult = MpvReplyBody | typeof DROP | undefined
export type Responder = (cmd: MpvCommand, child: FakeMpvChild) => ResponderResult | Promise<ResponderResult>

/** A command name (`'seek'`), a name plus first argument (`['get_property', 'time-pos']`), or a predicate. */
export type CommandMatch = string | [string, unknown] | ((cmd: MpvCommand) => boolean)

export interface FakeMpvOptions {
  listen?: 'immediate' | 'manual'
  autoPlay?: boolean
  ignoreSigterm?: boolean
  unkillable?: boolean
  unlinkSocketOnExit?: boolean
  spawnError?: string
  properties?: Record<string, unknown>
}

export interface HeldCommand {
  /** Resolves with the command once it arrives. */
  received: Promise<MpvCommand>
  /** Process it now and reply (late); `reply` overrides the default body. */
  release(reply?: MpvReplyBody): void
  /** Never process or answer it. */
  drop(): void
}

function matches(match: CommandMatch, cmd: MpvCommand): boolean {
  if (typeof match === 'function') return match(cmd)
  const c = Array.isArray(cmd.command) ? cmd.command : []
  if (typeof match === 'string') return c[0] === match
  return c[0] === match[0] && c[1] === match[1]
}

function describeMatch(match: CommandMatch): string {
  return typeof match === 'function' ? 'predicate' : JSON.stringify(match)
}

// ── Fake pids and the process.kill route (one per worker process) ───────────

interface PidRegistry {
  next: number
  children: Map<number, FakeMpvChild>
}
const REGISTRY_KEY = Symbol.for('radiobox.fakeMpv.pids')
const globalRegistry = globalThis as unknown as Record<symbol, PidRegistry | undefined>

function pidRegistry(): PidRegistry {
  let reg = globalRegistry[REGISTRY_KEY]
  if (!reg) {
    // Above any OS pid_max (Linux PID_MAX_LIMIT is 2^22), so an unrouted
    // process.kill on a fake pid can only ever fail with ESRCH.
    reg = { next: 5_000_000, children: new Map() }
    globalRegistry[REGISTRY_KEY] = reg
    const realKill = process.kill.bind(process)
    const signalName = (s: string | number | undefined): string =>
      s === undefined ? 'SIGTERM' : s === 9 ? 'SIGKILL' : s === 15 ? 'SIGTERM' : String(s)
    process.kill = ((pid: number, signal?: string | number): true => {
      const child = reg!.children.get(pid)
      if (!child) return realKill(pid, signal)
      if (signal === 0) {
        if (child.exited) throw Object.assign(new Error('kill ESRCH'), { code: 'ESRCH' })
        return true
      }
      if (child.exited) throw Object.assign(new Error('kill ESRCH'), { code: 'ESRCH' })
      child.kill(signalName(signal) as NodeJS.Signals)
      return true
    }) as typeof process.kill
  }
  return reg
}

// ── Activity counter (flushIo's quiescence signal) ───────────────────────────

let ioActivity = 0
function bump(): void {
  ioActivity += 1
}

// ── The fake child ───────────────────────────────────────────────────────────

export class FakeMpvChild extends EventEmitter {
  readonly pid: number
  readonly args: string[]
  readonly spawnOptions: unknown
  readonly stdout = new PassThrough()
  readonly stderr = new PassThrough()
  readonly stdin = null
  exitCode: number | null = null
  signalCode: NodeJS.Signals | null = null
  killed = false
  exited = false
  readonly signals: string[] = []
  readonly commands: MpvCommand[] = []
  readonly properties: Record<string, unknown>
  readonly socketPath: string | null
  connections = 0

  /** The options this child was spawned with (fakeMpv.defaults at spawn time). */
  readonly opts: FakeMpvOptions
  private server: Server | null = null
  private readonly sockets = new Set<Socket>()
  private readonly observed = new Map<string, number>()
  private responders: Array<{ match: CommandMatch; fn: Responder; once: boolean }> = []
  private readonly harness: FakeMpvHarness

  constructor(harness: FakeMpvHarness, args: string[], spawnOptions: unknown, opts: FakeMpvOptions) {
    super()
    this.harness = harness
    this.args = [...args]
    this.spawnOptions = spawnOptions
    this.opts = opts
    const reg = pidRegistry()
    this.pid = reg.next++
    reg.children.set(this.pid, this)

    const ipcArg = this.args.find((a) => a.startsWith('--input-ipc-server='))
    this.socketPath = ipcArg ? ipcArg.slice('--input-ipc-server='.length) : null

    const pauseArg = this.arg('--pause')
    const volumeArg = this.arg('--volume')
    this.properties = {
      pause: pauseArg === true || pauseArg === 'yes',
      volume: typeof volumeArg === 'string' && Number.isFinite(Number(volumeArg)) ? Number(volumeArg) : 100,
      ...(opts.properties ?? {}),
    }
  }

  // ── Args ──

  /** The URL mpv was asked to play (its last argument). */
  get url(): string | undefined {
    return this.args[this.args.length - 1]
  }

  /** Value of the LAST `--name=value` arg; `true` for a bare `--name`; undefined if absent. */
  arg(name: string): string | true | undefined {
    let found: string | true | undefined
    for (const a of this.args) {
      if (a === name) found = true
      else if (a.startsWith(`${name}=`)) found = a.slice(name.length + 1)
    }
    return found
  }

  hasArg(name: string): boolean {
    return this.arg(name) !== undefined
  }

  // ── Process ──

  kill(signal: NodeJS.Signals | number = 'SIGTERM'): boolean {
    const sig = signal === 9 ? 'SIGKILL' : signal === 15 ? 'SIGTERM' : String(signal)
    if (this.exited) return false
    this.signals.push(sig)
    this.killed = true
    bump()
    if (this.opts.unkillable) return true
    if (sig === 'SIGTERM' && this.opts.ignoreSigterm) return true
    realSetImmediate(() => this.exit(null, sig as NodeJS.Signals))
    return true
  }

  /** Die now: `exit(code)` for a crash/exit with a code, `exit(null, 'SIGKILL')` for a signal death. */
  exit(code: number | null = 0, signal: NodeJS.Signals | null = null): void {
    if (this.exited) return
    this.exited = true
    bump()
    this.closeServer()
    for (const s of this.sockets) s.destroy()
    this.sockets.clear()
    this.exitCode = signal ? null : code
    this.signalCode = signal
    this.emit('exit', this.exitCode, this.signalCode)
    this.stdout.end()
    this.stderr.end()
    realSetImmediate(() => this.emit('close', this.exitCode, this.signalCode))
  }

  emitError(err: Error): void {
    bump()
    this.emit('error', err)
  }

  // ── IPC server ──

  get listening(): boolean {
    return this.server !== null
  }

  get connected(): boolean {
    return this.sockets.size > 0
  }

  listen(): void {
    if (this.exited) throw new Error('fakeMpv: listen() on an exited child')
    if (this.server) return
    const path = this.socketPath
    if (!path) throw new Error('fakeMpv: mpv was spawned without --input-ipc-server=')
    if (Buffer.byteLength(path) > 103) throw new Error(`fakeMpv: socket path too long for a unix socket: ${path}`)
    // mpv unlinks a leftover path before it binds.
    if (existsSync(path)) unlinkSync(path)
    const server = createServer((sock) => this.onConnection(sock))
    server.on('error', (err) => {
      process.stderr.write(`fakeMpv: IPC server error on ${path}: ${String(err)}\n`)
    })
    server.listen(path) // binds synchronously: the file exists on return
    this.server = server
    this.harness.socketOwner.set(path, this)
    bump()
  }

  private closeServer(): void {
    const server = this.server
    if (!server) return
    this.server = null
    const path = this.socketPath!
    const ownsPath = this.harness.socketOwner.get(path) === this
    if (ownsPath) this.harness.socketOwner.delete(path)
    // Node unlinks a unix socket path when its server closes. Real mpv leaves
    // its socket file behind, and a newer child may already own the path, so
    // move whatever is there aside across the close and put it back.
    const keep = existsSync(path) && (!ownsPath || !this.opts.unlinkSocketOnExit)
    if (keep) {
      const aside = `${path}.aside`
      renameSync(path, aside)
      server.close()
      renameSync(aside, path)
    } else {
      server.close()
    }
  }

  private onConnection(sock: Socket): void {
    this.connections += 1
    this.sockets.add(sock)
    bump()
    let buf = ''
    sock.setEncoding('utf8')
    sock.on('data', (chunk: string) => {
      buf += chunk
      const lines = buf.split('\n')
      buf = lines.pop() ?? ''
      for (const line of lines) {
        const trimmed = line.trim()
        if (!trimmed) continue
        let cmd: MpvCommand
        try {
          cmd = JSON.parse(trimmed) as MpvCommand
        } catch {
          cmd = { raw: trimmed }
        }
        this.commands.push(cmd)
        bump()
        this.emit('fake:command', cmd)
        void this.handle(cmd, sock)
      }
    })
    sock.on('error', () => { /* peer went away */ })
    sock.on('close', () => {
      this.sockets.delete(sock)
      bump()
    })
  }

  private async handle(cmd: MpvCommand, sock: Socket): Promise<void> {
    let result: ResponderResult
    for (let i = this.responders.length - 1; i >= 0; i--) {
      const r = this.responders[i]
      if (!matches(r.match, cmd)) continue
      if (r.once) this.responders.splice(i, 1)
      result = await r.fn(cmd, this)
      break
    }
    if (result === DROP || this.exited) return
    const { reply, followUps } = this.process(cmd)
    // A responder's body replaces the default one (error defaults to success).
    const body = result ? { error: 'success', ...result } : reply
    const out = cmd.request_id === undefined ? body : { request_id: cmd.request_id, ...body }
    this.writeTo(sock, out)
    for (const msg of followUps) this.broadcast(msg)
  }

  /** Default mpv semantics: side effects, the reply body, then any events mpv sends after it. */
  private process(cmd: MpvCommand): { reply: MpvReplyBody; followUps: Record<string, unknown>[] } {
    const c = Array.isArray(cmd.command) ? cmd.command : []
    const name = c[0]
    const followUps: Record<string, unknown>[] = []
    if (name === 'get_property') {
      const value = this.properties[String(c[1])]
      return value === undefined
        ? { reply: { error: 'property unavailable' }, followUps }
        : { reply: { error: 'success', data: value }, followUps }
    }
    if (name === 'set_property') {
      const prop = String(c[1])
      const prev = this.properties[prop]
      this.properties[prop] = c[2]
      const id = this.observed.get(prop)
      if (id !== undefined && !Object.is(prev, c[2])) {
        followUps.push({ event: 'property-change', id, name: prop, data: c[2] })
      }
      return { reply: { error: 'success' }, followUps }
    }
    if (name === 'observe_property') {
      const id = Number(c[1])
      const prop = String(c[2])
      this.observed.set(prop, id)
      if (prop === 'idle-active' && this.opts.autoPlay) this.properties['idle-active'] = false
      const value = this.properties[prop]
      if (value !== undefined) followUps.push({ event: 'property-change', id, name: prop, data: value })
      return { reply: { error: 'success' }, followUps }
    }
    if (name === 'quit') {
      realSetImmediate(() => this.exit(0))
      return { reply: { error: 'success' }, followUps }
    }
    return { reply: { error: 'success' }, followUps }
  }

  private writeTo(sock: Socket, msg: unknown): void {
    if (sock.destroyed) return
    sock.write(JSON.stringify(msg) + '\n')
    bump()
  }

  private broadcast(msg: unknown): void {
    for (const s of this.sockets) this.writeTo(s, msg)
  }

  // ── Scripting ──

  respond(match: CommandMatch, fn: Responder, opts: { once?: boolean } = {}): void {
    this.responders.push({ match, fn, once: opts.once ?? false })
  }

  hold(match: CommandMatch): HeldCommand {
    let onReceived!: (cmd: MpvCommand) => void
    const received = new Promise<MpvCommand>((resolve) => { onReceived = resolve })
    let settle!: (r: ResponderResult) => void
    const decided = new Promise<ResponderResult>((resolve) => { settle = resolve })
    this.respond(match, (cmd) => {
      onReceived(cmd)
      return decided
    }, { once: true })
    return {
      received,
      release: (reply?: MpvReplyBody) => settle(reply),
      drop: () => settle(DROP),
    }
  }

  commandsNamed(name: string): MpvCommand[] {
    return this.commands.filter((c) => Array.isArray(c.command) && c.command[0] === name)
  }

  /** The `command` arrays of every command named `name`, e.g. `sent('seek')` → `[['seek', 110, 'absolute']]`. */
  sent(name: string): unknown[][] {
    return this.commandsNamed(name).map((c) => c.command as unknown[])
  }

  waitForCommand(match: CommandMatch, opts: { from?: number; timeoutMs?: number } = {}): Promise<MpvCommand> {
    const from = opts.from ?? 0
    const existing = this.commands.slice(from).find((c) => matches(match, c))
    if (existing) return Promise.resolve(existing)
    return new Promise((resolve, reject) => {
      const timer = realSetTimeout(() => {
        this.off('fake:command', onCommand)
        reject(new Error(`fakeMpv: no command matching ${describeMatch(match)} within ${opts.timeoutMs ?? DEFAULT_WAIT_MS} ms (got ${JSON.stringify(this.commands.map((c) => c.command))})`))
      }, opts.timeoutMs ?? DEFAULT_WAIT_MS)
      const onCommand = (cmd: MpvCommand): void => {
        if (this.commands.indexOf(cmd) < from || !matches(match, cmd)) return
        realClearTimeout(timer)
        this.off('fake:command', onCommand)
        resolve(cmd)
      }
      this.on('fake:command', onCommand)
    })
  }

  observedId(name: string): number | undefined {
    return this.observed.get(name)
  }

  setProperty(name: string, value: unknown): void {
    this.properties[name] = value
  }

  emitProperty(name: string, data: unknown): void {
    this.properties[name] = data
    const id = this.observed.get(name)
    if (id === undefined) {
      throw new Error(`fakeMpv: '${name}' is not observed by the resolver (IPC not connected/subscribed?)`)
    }
    this.broadcast({ event: 'property-change', id, name, data })
  }

  /** mpv started playing: idle-active=false. */
  play(): void {
    this.emitProperty('idle-active', false)
  }

  /** Advance playback-time (and time-pos) by `dtS` seconds and emit playback-time. */
  tickPlaybackTime(dtS: number): void {
    const now = (typeof this.properties['playback-time'] === 'number' ? (this.properties['playback-time'] as number) : 0) + dtS
    this.properties['time-pos'] = now
    this.emitProperty('playback-time', now)
  }

  emitEvent(obj: Record<string, unknown>): void {
    this.broadcast(obj)
  }

  writeRaw(chunk: string | Buffer): void {
    for (const s of this.sockets) {
      if (!s.destroyed) s.write(chunk)
    }
    bump()
  }
}

// ── The harness ──────────────────────────────────────────────────────────────

function makeSocketDir(): string {
  const base = tmpdir()
  // A unix socket path must fit in ~104 bytes (macOS).
  const root = Buffer.byteLength(base) > 70 ? '/tmp' : base
  return mkdtempSync(join(root, 'fakempv-'))
}

export class FakeMpvHarness {
  readonly socketPath: string
  readonly children: FakeMpvChild[] = []
  readonly execCalls: string[] = []
  readonly otherSpawns: Array<{ command: string; args: string[] }> = []
  /** @internal which live child currently has its socket at a path. */
  readonly socketOwner = new Map<string, FakeMpvChild>()
  private opts: FakeMpvOptions = {}
  private spawnHooks: Array<(child: FakeMpvChild) => void> = []
  private readonly dir: string

  constructor() {
    this.dir = makeSocketDir()
    this.socketPath = join(this.dir, 'mpv.sock')
    const dir = this.dir
    process.on('exit', () => {
      try { rmSync(dir, { recursive: true, force: true }) } catch { /* ignore */ }
    })
  }

  defaults(opts: FakeMpvOptions): void {
    this.opts = {
      ...this.opts,
      ...opts,
      properties: { ...(this.opts.properties ?? {}), ...(opts.properties ?? {}) },
    }
  }

  onSpawn(fn: (child: FakeMpvChild) => void): void {
    this.spawnHooks.push(fn)
  }

  latest(): FakeMpvChild {
    const c = this.children[this.children.length - 1]
    if (!c) throw new Error('fakeMpv: no mpv has been spawned')
    return c
  }

  async waitForChild(count: number, opts: { timeoutMs?: number } = {}): Promise<FakeMpvChild> {
    await waitUntil(() => this.children.length >= count, {
      timeoutMs: opts.timeoutMs,
      message: `fakeMpv: expected ${count} mpv spawn(s), have ${this.children.length}`,
    })
    return this.children[count - 1]
  }

  leaveStaleSocket(): void {
    if (existsSync(this.socketPath)) unlinkSync(this.socketPath)
    const server = createServer()
    server.listen(this.socketPath)
    const aside = `${this.socketPath}.aside`
    renameSync(this.socketPath, aside)
    server.close()
    renameSync(aside, this.socketPath)
  }

  reset(): void {
    for (const c of this.children) {
      if (!c.exited) c.exit(null, 'SIGKILL')
    }
    this.children.length = 0
    this.execCalls.length = 0
    this.otherSpawns.length = 0
    this.socketOwner.clear()
    this.opts = {}
    this.spawnHooks = []
    if (existsSync(this.socketPath)) {
      try { unlinkSync(this.socketPath) } catch { /* ignore */ }
    }
  }

  /** @internal the mocked `spawn`. */
  spawn(command: string, args: readonly string[] = [], options?: unknown): FakeMpvChild | EventEmitter {
    if (command !== 'mpv') {
      this.otherSpawns.push({ command, args: [...args] })
      const other = Object.assign(new EventEmitter(), {
        pid: undefined, exitCode: null, signalCode: null, stdout: new PassThrough(), stderr: new PassThrough(),
        kill: () => false,
      })
      realSetImmediate(() => other.emit('error', enoent(command)))
      return other
    }
    const child = new FakeMpvChild(this, [...args], options, { ...this.opts })
    if (child.socketPath === PRODUCTION_SOCKET_PATH) {
      throw new Error(`fakeMpv: mpv spawned on the production IPC socket ${PRODUCTION_SOCKET_PATH}; call initMpvIpcSocketPath(fakeMpv.socketPath) first`)
    }
    this.children.push(child)
    bump()
    for (const hook of this.spawnHooks) hook(child)
    const spawnError = child.opts.spawnError
    if (spawnError) {
      realSetImmediate(() => child.emitError(Object.assign(new Error(`spawn mpv ${spawnError}`), { code: spawnError })))
      return child
    }
    if ((child.opts.listen ?? 'immediate') === 'immediate') child.listen()
    return child
  }
}

function enoent(command: string): Error {
  return Object.assign(new Error(`spawn ${command} ENOENT (fakeMpv: not faked)`), { code: 'ENOENT', errno: -2, syscall: `spawn ${command}` })
}

export const fakeMpv = new FakeMpvHarness()

// ── Module mocks ─────────────────────────────────────────────────────────────

type ExecCallback = (err: Error | null, stdout: string, stderr: string) => void

function fakeExecLike(label: string) {
  return (...argv: unknown[]): EventEmitter => {
    const cb = argv.find((a) => typeof a === 'function') as ExecCallback | undefined
    const text = argv
      .filter((a) => typeof a === 'string' || Array.isArray(a))
      .map((a) => (Array.isArray(a) ? a.join(' ') : a))
      .join(' ')
    fakeMpv.execCalls.push(text)
    const proc = new EventEmitter()
    realSetImmediate(() => {
      const err = Object.assign(new Error(`${label} ${text}: not faked (fakeMpv)`), { code: 127 })
      cb?.(err, '', '')
      proc.emit('exit', 127, null)
      proc.emit('close', 127, null)
    })
    return proc
  }
}

/** `vi.mock('node:child_process', (orig) => import(...).then((m) => m.mockChildProcess(orig)))` */
export async function mockChildProcess<T extends Record<string, unknown>>(
  importOriginal: () => Promise<T>,
  overrides: Partial<Record<keyof T | string, unknown>> = {},
): Promise<T> {
  const actual = await importOriginal()
  const fakes: Record<string, unknown> = {
    spawn: (command: string, args?: readonly string[], options?: unknown) => fakeMpv.spawn(command, args, options),
    exec: fakeExecLike('exec'),
    execFile: fakeExecLike('execFile'),
    ...overrides,
  }
  const actualDefault = (actual as Record<string, unknown>).default as Record<string, unknown> | undefined
  return {
    ...actual,
    ...fakes,
    default: { ...(actualDefault ?? {}), ...fakes },
  } as T
}

/** `vi.mock('node:timers/promises', (orig) => import(...).then((m) => m.mockTimersPromises(orig)))` */
export async function mockTimersPromises<T extends Record<string, unknown>>(importOriginal: () => Promise<T>): Promise<T> {
  const actual = await importOriginal()
  const setTimeoutP = <V = void>(ms?: number, value?: V, options?: { signal?: AbortSignal }): Promise<V> =>
    new Promise<V>((resolve, reject) => {
      const signal = options?.signal
      if (signal?.aborted) {
        reject(signal.reason ?? Object.assign(new Error('The operation was aborted'), { name: 'AbortError' }))
        return
      }
      // Looked up at call time, so a fake clock installed later applies.
      const handle = globalThis.setTimeout(() => {
        signal?.removeEventListener('abort', onAbort)
        resolve(value as V)
      }, ms)
      const onAbort = (): void => {
        globalThis.clearTimeout(handle)
        reject(signal!.reason ?? Object.assign(new Error('The operation was aborted'), { name: 'AbortError' }))
      }
      signal?.addEventListener('abort', onAbort, { once: true })
    })
  const actualDefault = (actual as Record<string, unknown>).default as Record<string, unknown> | undefined
  return {
    ...actual,
    setTimeout: setTimeoutP,
    default: { ...(actualDefault ?? {}), setTimeout: setTimeoutP },
  } as T
}

// ── Clock helpers ────────────────────────────────────────────────────────────

/** The timers a fake clock may take over without starving socket I/O. */
export const FAKE_CLOCK_TIMERS = ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] as const

export function useFakeClock(): void {
  vi.useFakeTimers({ toFake: [...FAKE_CLOCK_TIMERS] })
}

function realTurn(): Promise<void> {
  return new Promise((resolve) => realSetImmediate(resolve))
}

/**
 * Yield to the real event loop until the fake mpv has seen no IPC traffic for
 * a few consecutive turns: a command, its reply and the resolver's reaction
 * to it have all run.
 */
export async function flushIo(opts: { quietTurns?: number; maxTurns?: number } = {}): Promise<void> {
  const quietTurns = opts.quietTurns ?? 4
  const maxTurns = opts.maxTurns ?? 1_000
  let quiet = 0
  let last = ioActivity
  for (let i = 0; i < maxTurns && quiet < quietTurns; i++) {
    await realTurn()
    if (ioActivity === last) {
      quiet += 1
    } else {
      quiet = 0
      last = ioActivity
    }
  }
}

/** Move the fake clock forward by `ms`, in steps, flushing real I/O between steps. */
export async function advance(ms: number, opts: { stepMs?: number } = {}): Promise<void> {
  const step = opts.stepMs ?? 10
  await flushIo()
  let left = ms
  while (left > 0) {
    const d = Math.min(step, left)
    await vi.advanceTimersByTimeAsync(d)
    left -= d
    await flushIo()
  }
}

/** Advance the fake clock until `pred()` holds; fails after `maxMs` of fake time. */
export async function advanceUntil(
  pred: () => boolean,
  opts: { stepMs?: number; maxMs?: number; message?: string } = {},
): Promise<void> {
  const step = opts.stepMs ?? 10
  const maxMs = opts.maxMs ?? 30_000
  await flushIo()
  let elapsed = 0
  while (!pred()) {
    if (elapsed >= maxMs) throw new Error(opts.message ?? `fakeMpv.advanceUntil: condition not met within ${maxMs} ms of fake time`)
    await vi.advanceTimersByTimeAsync(step)
    elapsed += step
    await flushIo()
  }
}

/**
 * Await `promise`. Under a fake clock, advance it (flushing I/O) until the
 * promise settles; under real timers, just await it.
 */
export async function drive<T>(promise: Promise<T>, opts: { stepMs?: number; maxMs?: number } = {}): Promise<T> {
  if (!vi.isFakeTimers()) return promise
  let settled = false
  const tracked = promise.then(
    (v) => { settled = true; return v },
    (e) => { settled = true; throw e },
  )
  // Keep an early rejection from surfacing as unhandled while we advance.
  tracked.catch(() => {})
  await advanceUntil(() => settled, {
    stepMs: opts.stepMs,
    maxMs: opts.maxMs ?? 60_000,
    message: `fakeMpv.drive: promise did not settle within ${opts.maxMs ?? 60_000} ms of fake time`,
  })
  return tracked
}

/** Real-time poll until `pred()` holds (the fake clock does not move). */
export async function waitUntil(
  pred: () => boolean,
  opts: { timeoutMs?: number; message?: string } = {},
): Promise<void> {
  const timeoutMs = opts.timeoutMs ?? DEFAULT_WAIT_MS
  let timedOut = false
  const timer = realSetTimeout(() => { timedOut = true }, timeoutMs)
  try {
    while (!pred()) {
      if (timedOut) throw new Error(opts.message ?? `fakeMpv.waitUntil: condition not met within ${timeoutMs} ms`)
      await flushIo({ quietTurns: 1, maxTurns: 50 })
      await new Promise((resolve) => realSetTimeout(resolve, 2))
    }
  } finally {
    realClearTimeout(timer)
  }
}
