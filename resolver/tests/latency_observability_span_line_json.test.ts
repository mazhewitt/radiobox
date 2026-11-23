/**
 * latency-observability: the resolver's span line is one parseable JSON object
 * carrying every radiobox.span/v1 required field with its documented type.
 *
 * The span goes through a real Fastify (pino) logger into a captured stream,
 * so the assertion is on the raw emitted line, not on the object handed to it.
 */
import { randomUUID } from 'node:crypto'
import { Writable } from 'node:stream'
import Fastify from 'fastify'
import { describe, expect, it } from 'vitest'
import { runWithTurnId, withSpan } from '../src/span.js'

const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

function capturingLogger() {
  const lines: string[] = []
  const stream = new Writable({
    write(chunk, _enc, cb) {
      lines.push(...chunk.toString().split('\n').filter((l: string) => l.length > 0))
      cb()
    },
  })
  const app = Fastify({ logger: { level: 'info', stream } })
  return { app, lines }
}

describe('latency-observability span line', () => {
  // spec: latency-observability/span-line-is-parseable-json
  it('resolver span line parses as JSON with every v1 field typed as documented', async () => {
    const { app, lines } = capturingLogger()
    const turnId = randomUUID()

    await new Promise<void>((resolve, reject) => {
      runWithTurnId(turnId, 'inherited', app.log, () => {
        withSpan('resolver.resolve', { tier: 'tier2', hits: 3, cached: false }, async () => 'ok')
          .then(() => resolve(), reject)
      })
    })

    const spanLines = lines.filter((l) => l.includes('"schema":"radiobox.span/v1"'))
    expect(spanLines).toHaveLength(1)
    const span = JSON.parse(spanLines[0])

    expect(span.schema).toBe('radiobox.span/v1')
    expect(typeof span.turn_id).toBe('string')
    expect(span.turn_id).toMatch(UUID_V4)
    expect(span.turn_id).toBe(turnId)
    expect(span.component).toBe('resolver')
    expect(['satellite', 'orchestrator', 'resolver']).toContain(span.component)
    expect(typeof span.stage).toBe('string')
    expect(span.stage).toBe('resolver.resolve')
    expect(Number.isInteger(span.t_start_unix_ns)).toBe(true)
    expect(span.t_start_unix_ns).toBeGreaterThan(1_600_000_000_000_000_000)
    expect(Number.isInteger(span.dur_ms)).toBe(true)
    expect(span.dur_ms).toBeGreaterThanOrEqual(0)
    expect(typeof span.ok).toBe('boolean')
    expect(span.ok).toBe(true)
    expect(span.attrs).toBeTypeOf('object')
    expect(Array.isArray(span.attrs)).toBe(false)
    for (const value of Object.values(span.attrs)) {
      expect(['string', 'number', 'boolean']).toContain(typeof value)
    }
    expect(span.attrs).toEqual({ tier: 'tier2', hits: 3, cached: false })
  })
})
