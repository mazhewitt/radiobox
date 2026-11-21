import { describe, it, expect, vi } from 'vitest'
import { mkdtempSync, readFileSync, writeFileSync, existsSync, statSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  DEFAULT_THRESHOLDS,
  deriveHeard,
  deriveResumeFrom,
  pidPrefix,
  sameEdition,
  EpisodeMemory,
  type EpisodeRecord,
} from '../../src/episodeMemory.js'

const tmp = () => mkdtempSync(join(tmpdir(), 'episode-memory-'))

describe('deriveHeard', () => {
  // spec: episode-navigation/stopping-late-marks-it-heard-without-end-of-file
  it('is true at exactly 90% of a known duration and false just below', () => {
    const dur = 1000
    expect(deriveHeard({ eof: false, max_position_s: 900, duration_s: dur })).toBe(true)
    expect(deriveHeard({ eof: false, max_position_s: 899, duration_s: dur })).toBe(false)
  })

  it('is true on eof regardless of position', () => {
    expect(deriveHeard({ eof: true, max_position_s: 0, duration_s: null })).toBe(true)
  })

  it('is false when the duration is unknown and there was no eof', () => {
    expect(deriveHeard({ eof: false, max_position_s: 99999, duration_s: null })).toBe(false)
  })

  it('honours a caller-supplied threshold', () => {
    expect(deriveHeard({ eof: false, max_position_s: 500, duration_s: 1000 }, { heardFraction: 0.5, resumeFloorS: 120 })).toBe(true)
  })
})

describe('deriveResumeFrom', () => {
  it('is null at 119 s and the position at 120 s', () => {
    expect(deriveResumeFrom({ last_position_s: 119 })).toBeNull()
    expect(deriveResumeFrom({ last_position_s: 120 })).toBe(120)
  })

  it('floors to whole seconds', () => {
    expect(deriveResumeFrom({ last_position_s: 840.7 })).toBe(840)
    expect(deriveResumeFrom({ last_position_s: 119.9 })).toBeNull()
  })
})

describe('pidPrefix', () => {
  it('maps the known BBC pid shapes', () => {
    expect(pidPrefix('m0016abc')).toBe('m0')
    expect(pidPrefix('w3ct6xyz')).toBe('w3ct')
    expect(pidPrefix('p0abc123')).toBe('p0')
    expect(pidPrefix('b006qshd')).toBe('b0')
  })
})

describe('sameEdition', () => {
  const r4 = { episode_pid: 'm0016abc', duration_s: 1680 } // 28 min

  it('rejects a different pid prefix', () => {
    expect(sameEdition(r4, { episode_pid: 'w3ct6xyz', duration_s: 1680 })).toBe(false)
  })

  it('rejects a 9-minute item against a 28-minute anchor', () => {
    expect(sameEdition(r4, { episode_pid: 'm0099zzz', duration_s: 540 })).toBe(false)
  })

  it('accepts 27 minutes against a 28-minute anchor', () => {
    expect(sameEdition(r4, { episode_pid: 'm0099zzz', duration_s: 1620 })).toBe(true)
  })

  it('uses the 120 s floor for short anchors (6 min vs 7.5 min)', () => {
    expect(sameEdition({ episode_pid: 'p0abc123', duration_s: 360 }, { episode_pid: 'p0def456', duration_s: 450 })).toBe(true)
  })

  it('treats both-unknown as the same edition and one-unknown as different', () => {
    expect(sameEdition({ episode_pid: 'm0a', duration_s: null }, { episode_pid: 'm0b', duration_s: null })).toBe(true)
    expect(sameEdition(r4, { episode_pid: 'm0b', duration_s: null })).toBe(false)
    expect(sameEdition({ episode_pid: 'm0a', duration_s: null }, r4)).toBe(false)
  })
})

describe('EpisodeMemory store', () => {
  // spec: episode-navigation/finishing-an-episode-marks-it-heard
  // spec: episode-navigation/stopping-part-way-records-a-resume-position
  it('round-trips observed records through a file', () => {
    const path = join(tmp(), 'episode-memory.json')
    const a = new EpisodeMemory(path)
    a.load()
    a.observe('m0016abc', 'b006qshd', 840, 1680)
    a.save()

    const raw = JSON.parse(readFileSync(path, 'utf8')) as Record<string, EpisodeRecord>
    expect(Object.keys(raw)).toEqual(['m0016abc'])
    expect(raw['m0016abc'].programme_id).toBe('b006qshd')

    const b = new EpisodeMemory(path)
    b.load()
    expect(b.get('m0016abc')?.last_position_s).toBe(840)
    expect(b.flags('m0016abc')).toEqual({
      heard: false,
      resume_from_s: 840,
      last_played_at: b.get('m0016abc')!.last_played_at,
    })
    expect(b.flags('nosuchpid')).toEqual({ heard: false, resume_from_s: null, last_played_at: null })
  })

  it('flags carry the record last_played_at as RFC 3339, null when never played', () => {
    const at = new Date('2026-09-11T18:04:05.000Z')
    const m = new EpisodeMemory(join(tmp(), 'm.json'), undefined, () => at)
    m.observe('m0016abc', 'b006qshd', 840, 1680)
    expect(m.flags('m0016abc').last_played_at).toBe('2026-09-11T18:04:05.000Z')
    expect(m.flags('m0016zzz').last_played_at).toBeNull()
  })

  // spec: episode-navigation/rewinding-moves-the-resume-point-but-not-the-heard-judgement
  it('keeps the furthest position when the user rewinds', () => {
    const m = new EpisodeMemory(join(tmp(), 'm.json'))
    m.observe('m0016abc', 'b006qshd', 1200, 1680)
    m.observe('m0016abc', 'b006qshd', 300, 1680)
    expect(m.get('m0016abc')?.max_position_s).toBe(1200)
    expect(m.flags('m0016abc').resume_from_s).toBe(300)
  })

  // spec: episode-navigation/finishing-an-episode-marks-it-heard
  it('markEof sets heard and pins the positions to the duration', () => {
    const m = new EpisodeMemory(join(tmp(), 'm.json'))
    m.observe('m0016abc', 'b006qshd', 100, 1680)
    m.markEof('m0016abc')
    const rec = m.get('m0016abc')!
    expect(rec.eof).toBe(true)
    expect(rec.max_position_s).toBe(1680)
    expect(rec.last_position_s).toBe(1680)
    expect(m.flags('m0016abc').heard).toBe(true)
  })

  it('loads a corrupt file as empty and warns', () => {
    const path = join(tmp(), 'corrupt.json')
    writeFileSync(path, '{ not json at all')
    const warn = vi.fn()
    const m = new EpisodeMemory(path, { warn })
    m.load()
    expect(m.get('m0016abc')).toBeUndefined()
    expect(warn).toHaveBeenCalled()
  })

  it('loads a wrong-shape file as empty and warns', () => {
    const path = join(tmp(), 'array.json')
    writeFileSync(path, '[1,2,3]')
    const warn = vi.fn()
    const m = new EpisodeMemory(path, { warn })
    m.load()
    expect(m.get('m0016abc')).toBeUndefined()
    expect(warn).toHaveBeenCalled()
  })

  it('loads a missing file as empty without warning', () => {
    const warn = vi.fn()
    const m = new EpisodeMemory(join(tmp(), 'absent.json'), { warn })
    m.load()
    expect(warn).not.toHaveBeenCalled()
    expect(m.get('m0016abc')).toBeUndefined()
  })

  it('prunes entries older than 180 days on save and keeps recent ones', () => {
    const path = join(tmp(), 'prune.json')
    const now = new Date('2026-09-11T12:00:00.000Z')
    const day = 24 * 60 * 60 * 1000
    writeFileSync(
      path,
      JSON.stringify({
        old: {
          programme_id: 'b006qshd',
          last_position_s: 10,
          max_position_s: 10,
          duration_s: 100,
          eof: false,
          last_played_at: new Date(now.getTime() - 200 * day).toISOString(),
        },
        recent: {
          programme_id: 'b006qshd',
          last_position_s: 10,
          max_position_s: 10,
          duration_s: 100,
          eof: false,
          last_played_at: new Date(now.getTime() - 1 * day).toISOString(),
        },
      }),
    )
    const m = new EpisodeMemory(path, undefined, () => now)
    m.load()
    m.save()
    const raw = JSON.parse(readFileSync(path, 'utf8')) as Record<string, EpisodeRecord>
    expect(Object.keys(raw)).toEqual(['recent'])
    expect(m.get('old')).toBeUndefined()
  })

  it('warns and does not throw when the path is unwritable, leaving no temp file', () => {
    const dir = tmp()
    const path = join(dir, 'no', 'such', 'dir', 'm.json')
    const warn = vi.fn()
    const m = new EpisodeMemory(path, { warn })
    m.observe('m0016abc', 'b006qshd', 840, 1680)
    expect(() => m.save()).not.toThrow()
    expect(warn).toHaveBeenCalled()
    expect(existsSync(`${path}.tmp`)).toBe(false)
  })

  it('writes in place, preserving the inode of a pre-seeded file (single-file bind mount)', () => {
    // Production mounts the host file into the container by inode
    // (`Volume=/var/lib/radiobox/episode-memory.json:/app/…`). A temp+rename
    // "atomic" write swaps the inode and the host file never changes — seen on
    // the dev VM: `{}` on the host after a play/stop/restart cycle.
    const path = join(tmp(), 'seeded.json')
    writeFileSync(path, '{}')
    const inoBefore = statSync(path).ino
    const m = new EpisodeMemory(path)
    m.load()
    m.observe('m0016abc', 'b006qshd', 840, 1680)
    m.save()
    expect(statSync(path).ino).toBe(inoBefore)
    expect(JSON.parse(readFileSync(path, 'utf8')).m0016abc.last_position_s).toBe(840)
  })

  it('fromEnv honours RADIOBOX_EPISODE_MEMORY_PATH', () => {
    const path = join(tmp(), 'env.json')
    const prev = process.env.RADIOBOX_EPISODE_MEMORY_PATH
    process.env.RADIOBOX_EPISODE_MEMORY_PATH = path
    try {
      const m = EpisodeMemory.fromEnv()
      m.observe('m0016abc', 'b006qshd', 300, 1680)
      m.save()
      expect(existsSync(path)).toBe(true)
    } finally {
      if (prev === undefined) delete process.env.RADIOBOX_EPISODE_MEMORY_PATH
      else process.env.RADIOBOX_EPISODE_MEMORY_PATH = prev
    }
  })
})

describe('DEFAULT_THRESHOLDS', () => {
  it('are the spec values', () => {
    expect(DEFAULT_THRESHOLDS).toEqual({ heardFraction: 0.9, resumeFloorS: 120 })
  })
})
