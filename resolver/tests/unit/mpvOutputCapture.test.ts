import { EventEmitter } from 'node:events'
import { PassThrough } from 'node:stream'
import type { ChildProcess } from 'node:child_process'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { attachMpvOutputCapture } from '../../src/mpvProcess.js'

function fakeChild() {
  return Object.assign(new EventEmitter(), {
    pid: 123,
    stdout: new PassThrough(),
    stderr: new PassThrough(),
  }) as unknown as ChildProcess & { stdout: PassThrough; stderr: PassThrough }
}

function captureMpvEntries() {
  const writes: string[] = []
  vi.spyOn(process.stderr, 'write').mockImplementation(((chunk: unknown) => {
    writes.push(String(chunk))
    return true
  }) as typeof process.stderr.write)
  return () =>
    writes
      .flatMap((w) => w.split('\n'))
      .filter(Boolean)
      .map((raw) => {
        try { return { raw, entry: JSON.parse(raw) } } catch { return null }
      })
      .filter((e): e is { raw: string; entry: any } => !!e && typeof e.entry.msg === 'string' && e.entry.msg.startsWith('mpv '))
}

const tick = () => new Promise((r) => setImmediate(r))

afterEach(() => { vi.restoreAllMocks() })

describe('attachMpvOutputCapture', () => {
  // spec: content-resolution-service/play-pause-stop-state-do-not-return-stream-urls
  it('redacts stream URLs from mpv stdout/stderr lines but keeps the rest of the line', async () => {
    const entries = captureMpvEntries()
    const child = fakeChild()
    attachMpvOutputCapture(child, { tier: 'tier1', source: 'bbc' } as any)

    child.stdout.write(' (+) Playing: https://x.invalid/r4.m3u8\n')
    child.stderr.write("Opening 'http://y.invalid/seg?a=1' failed\n")
    // URL split across two chunks, then unterminated line flushed on end
    child.stdout.write('Playing: https://z.inv')
    child.stdout.write('alid/live.m3u8')
    child.stdout.end()
    child.stderr.end()
    await tick()

    const got = entries()
    expect(got).toHaveLength(3)
    for (const { raw, entry } of got) {
      expect(raw).not.toMatch(/https?:\/\//)
      expect(raw).not.toMatch(/\.invalid/)
      expect(entry.mpv_line).toContain('[stream-url]')
    }
    const [out1, err1, out2] = [got.find((g) => g.entry.mpv_line.includes('(+)'))!, got.find((g) => g.entry.msg === 'mpv stderr')!, got[2]]
    expect(out1.entry.mpv_line).toBe(' (+) Playing: [stream-url]')
    expect(out1.entry.level).toBe(30)
    expect(err1.entry.mpv_line).toBe("Opening '[stream-url]' failed")
    expect(err1.entry.level).toBe(40)
    expect(out2.entry.mpv_line).toBe('Playing: [stream-url]')
  })
})
