import { describe, it, expect } from 'vitest'
import { createSerial } from '../../src/serialize.js'

describe('createSerial', () => {
  it('runs callbacks in submission order, never interleaved', async () => {
    const run = createSerial()
    const order: string[] = []

    const a = run(async () => {
      order.push('a-start')
      await delay(20)
      order.push('a-end')
      return 'A'
    })
    const b = run(async () => {
      order.push('b-start')
      await delay(5)
      order.push('b-end')
      return 'B'
    })

    const [ra, rb] = await Promise.all([a, b])
    expect(ra).toBe('A')
    expect(rb).toBe('B')
    expect(order).toEqual(['a-start', 'a-end', 'b-start', 'b-end'])
  })

  it('never has more than one body in-flight under concurrent load', async () => {
    const run = createSerial()
    let inFlight = 0
    let maxInFlight = 0

    const task = async () => {
      inFlight++
      maxInFlight = Math.max(maxInFlight, inFlight)
      await delay(2)
      inFlight--
    }

    await Promise.all(Array.from({ length: 10 }, () => run(task)))
    expect(maxInFlight).toBe(1)
  })

  it('releases the lock when a callback throws so subsequent calls proceed', async () => {
    const run = createSerial()
    let secondRan = false

    const failing = run(async () => {
      throw new Error('boom')
    })
    const ok = run(async () => {
      secondRan = true
      return 'ok'
    })

    await expect(failing).rejects.toThrow('boom')
    await expect(ok).resolves.toBe('ok')
    expect(secondRan).toBe(true)
  })

  it('isolates separate serial queues', async () => {
    const queue1 = createSerial()
    const queue2 = createSerial()
    const events: string[] = []

    await Promise.all([
      queue1(async () => {
        events.push('q1-start')
        await delay(10)
        events.push('q1-end')
      }),
      queue2(async () => {
        events.push('q2-start')
        await delay(2)
        events.push('q2-end')
      }),
    ])

    // q2 must have completed entirely before q1 finishes — proves the two
    // queues are independent (otherwise q2 would be queued behind q1).
    const q1End = events.indexOf('q1-end')
    const q2End = events.indexOf('q2-end')
    expect(q2End).toBeLessThan(q1End)
  })
})

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}
