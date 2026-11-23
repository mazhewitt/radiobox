/**
 * latency-observability: the raw line a resolver span lands on is the bare
 * JSON object — it begins with `{` and carries no text prefix or ANSI codes.
 *
 * Covers both emit paths of withSpan: the per-request Pino logger installed
 * by the onRequest hook (as resolver/src/index.ts wires it), and the
 * no-request-context fallback that writes straight to stderr.
 */
import { randomUUID } from 'node:crypto'
import { Writable } from 'node:stream'
import Fastify from 'fastify'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { runWithTurnId, withSpan } from '../src/span.js'

const ANSI = /\u001b\[/

function assertBareSpanLine(line: string): void {
  expect(line.startsWith('{')).toBe(true)
  expect(line.endsWith('}')).toBe(true)
  expect(ANSI.test(line)).toBe(false)
  expect(line.includes('\u001b')).toBe(false)
  expect(JSON.parse(line).schema).toBe('radiobox.span/v1')
}

describe('resolver span line shape', () => {
  afterEach(() => {
    vi.restoreAllMocks()
  })

  // spec: latency-observability/span-line-starts-with-the-json-object-unprefixed
  it('emits each span as an unprefixed JSON line with no ANSI codes', async () => {
    // Path 1: request-scoped Pino logger (the production wiring).
    const chunks: string[] = []
    const stream = new Writable({
      write(chunk, _enc, cb) {
        chunks.push(chunk.toString())
        cb()
      },
    })
    const app = Fastify({ logger: { stream, level: 'info' } })
    app.addHook('onRequest', (req, _reply, done) => {
      const turnId = (req.headers['x-radiobox-turn'] as string | undefined) ?? randomUUID()
      runWithTurnId(turnId, 'inherited', req.log, done)
    })
    app.get('/probe', async () => withSpan('resolver.probe', { k: 'v' }, async () => ({ ok: true })))
    try {
      const res = await app.inject({ method: 'GET', url: '/probe', headers: { 'x-radiobox-turn': randomUUID() } })
      expect(res.statusCode).toBe(200)
    } finally {
      await app.close()
    }
    const pinoLines = chunks.join('').split('\n').filter((l) => l.includes('radiobox.span/v1'))
    expect(pinoLines).toHaveLength(1)
    assertBareSpanLine(pinoLines[0])

    // Path 2: no request context — falls back to a raw stderr write.
    const written: string[] = []
    vi.spyOn(process.stderr, 'write').mockImplementation(((chunk: string | Uint8Array) => {
      written.push(chunk.toString())
      return true
    }) as typeof process.stderr.write)
    await withSpan('resolver.probe', {}, async () => 1)
    vi.restoreAllMocks()
    const stderrLines = written.join('').split('\n').filter((l) => l.includes('radiobox.span/v1'))
    expect(stderrLines).toHaveLength(1)
    assertBareSpanLine(stderrLines[0])
  })
})
