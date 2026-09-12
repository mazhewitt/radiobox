/**
 * Per-episode listening memory for BBC on-demand programmes (design Decisions
 * 2 and 3).
 *
 * This module is deliberately a **leaf**: it imports nothing from
 * `playback.js` / `mpvEvents.js` and takes the observed playback state as
 * parameters (architecture-debt 07 rule). The derivations are pure functions
 * with their thresholds as parameters so the spec's boundaries (90 % heard,
 * 120 s resume floor, the edition band) are testable without a store, a file
 * or a player.
 *
 * The store keeps records in RAM — `mpv` reports `playback-time` about once a
 * second and write-through would hammer the disk — and only touches the file
 * when a caller asks it to (`save()` on eof / pause / stop / next play). Every
 * file operation warns and never throws: memory is an enhancement, and a
 * broken memory file must never affect playback.
 */
import { readFileSync, writeFileSync, existsSync } from 'node:fs'

export interface EpisodeRecord {
  programme_id: string
  last_position_s: number
  max_position_s: number
  duration_s: number | null
  eof: boolean
  /** ISO-8601 timestamp of the last observation; drives the 180-day prune. */
  last_played_at: string
}

export interface EpisodeThresholds {
  /** Fraction of the duration the furthest position must reach to count as heard. */
  heardFraction: number
  /** Minimum last position, in seconds, that is worth resuming from. */
  resumeFloorS: number
}

export const DEFAULT_THRESHOLDS: EpisodeThresholds = { heardFraction: 0.9, resumeFloorS: 120 }

/**
 * `heard` = played to end-of-file, or the furthest position reached at least
 * `heardFraction` of a *known* duration. An unknown duration with no eof is
 * not enough to judge, so it is not heard.
 */
export function deriveHeard(
  rec: Pick<EpisodeRecord, 'eof' | 'max_position_s' | 'duration_s'>,
  t: EpisodeThresholds = DEFAULT_THRESHOLDS,
): boolean {
  if (rec.eof) return true
  if (rec.duration_s === null || !(rec.duration_s > 0)) return false
  return rec.max_position_s >= t.heardFraction * rec.duration_s
}

/**
 * `resume_from_s` = the last position when it is at or above the floor,
 * otherwise absent. Floored to whole seconds — the orchestrator speaks it and
 * the seek is absolute.
 */
export function deriveResumeFrom(
  rec: Pick<EpisodeRecord, 'last_position_s'>,
  t: EpisodeThresholds = DEFAULT_THRESHOLDS,
): number | null {
  const floored = Math.floor(rec.last_position_s)
  return floored >= t.resumeFloorS ? floored : null
}

export interface EditionKey {
  episode_pid: string
  duration_s: number | null
}

/**
 * The "edition" family a BBC pid belongs to. BBC pids have no structured
 * edition field, but the leading letters do separate the strands in practice
 * (Radio 4 `m0…`, World Service `w3ct…`, clips/bonus `p0…`, older brands
 * `b0…`).
 *
 * Rule: the first two characters, except that a pid starting with `w3ct`
 * yields `w3ct` (World Service pids share the `w3` head across strands, so two
 * characters would be too coarse).
 */
export function pidPrefix(pid: string): string {
  if (pid.startsWith('w3ct')) return 'w3ct'
  return pid.slice(0, 2)
}

export interface EditionBand {
  /** Absolute floor of the duration band, in seconds. */
  minBandS: number
  /** Band as a fraction of the anchor's duration; the larger of the two wins. */
  bandFraction: number
}

/**
 * Whether `item` belongs to the same edition as `anchor`: same pid prefix and
 * a duration within `max(minBandS, bandFraction × anchor.duration)` of the
 * anchor's. Durations unknown on both sides are treated as compatible; unknown
 * on exactly one side cannot be judged and is rejected, so the edition filter
 * never smuggles a mystery item into a filtered list.
 */
export function sameEdition(
  anchor: EditionKey,
  item: EditionKey,
  opts: EditionBand = { minBandS: 120, bandFraction: 0.25 },
): boolean {
  if (pidPrefix(anchor.episode_pid) !== pidPrefix(item.episode_pid)) return false
  if (anchor.duration_s === null && item.duration_s === null) return true
  if (anchor.duration_s === null || item.duration_s === null) return false
  const band = Math.max(opts.minBandS, opts.bandFraction * anchor.duration_s)
  return Math.abs(item.duration_s - anchor.duration_s) <= band
}

const DEFAULT_MEMORY_PATH = '/app/episode-memory.json'
const PRUNE_AFTER_MS = 180 * 24 * 60 * 60 * 1000

export interface EpisodeMemoryLogger {
  warn(obj: unknown, msg?: string): void
}

function isRecord(v: unknown): v is EpisodeRecord {
  if (typeof v !== 'object' || v === null) return false
  const r = v as Record<string, unknown>
  return (
    typeof r.programme_id === 'string' &&
    typeof r.last_position_s === 'number' &&
    typeof r.max_position_s === 'number' &&
    (typeof r.duration_s === 'number' || r.duration_s === null) &&
    typeof r.last_played_at === 'string'
  )
}

export class EpisodeMemory {
  private records = new Map<string, EpisodeRecord>()

  constructor(
    private readonly path: string,
    private readonly logger: EpisodeMemoryLogger = {
      warn: (obj, msg) => console.warn(`[resolver] ${msg ?? 'episode memory'}: ${JSON.stringify(obj)}`),
    },
    private readonly now: () => Date = () => new Date(),
  ) {}

  static fromEnv(logger?: EpisodeMemoryLogger): EpisodeMemory {
    return new EpisodeMemory(process.env.RADIOBOX_EPISODE_MEMORY_PATH ?? DEFAULT_MEMORY_PATH, logger)
  }

  /** Missing file → empty (first run). Corrupt or wrong-shape → empty + warn. Never throws. */
  load(): void {
    this.records = new Map()
    let raw: string
    try {
      if (!existsSync(this.path)) return
      raw = readFileSync(this.path, 'utf8')
    } catch (err) {
      this.logger.warn({ path: this.path, err: String(err) }, 'episode memory read failed; starting empty')
      return
    }
    let parsed: unknown
    try {
      parsed = JSON.parse(raw)
    } catch (err) {
      this.logger.warn({ path: this.path, err: String(err) }, 'episode memory is not valid JSON; starting empty')
      return
    }
    if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
      this.logger.warn({ path: this.path }, 'episode memory has the wrong shape; starting empty')
      return
    }
    for (const [pid, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!isRecord(value)) {
        this.logger.warn({ path: this.path, episode_pid: pid }, 'dropping malformed episode memory entry')
        continue
      }
      this.records.set(pid, { ...value, eof: value.eof === true })
    }
  }

  get(episodePid: string): EpisodeRecord | undefined {
    return this.records.get(episodePid)
  }

  /** RAM-only observation; call {@link save} at the durable moments. */
  observe(episodePid: string, programmeId: string, positionS: number, durationS: number | null): void {
    const prev = this.records.get(episodePid)
    this.records.set(episodePid, {
      programme_id: programmeId,
      last_position_s: positionS,
      max_position_s: Math.max(prev?.max_position_s ?? 0, positionS),
      duration_s: durationS ?? prev?.duration_s ?? null,
      eof: prev?.eof ?? false,
      last_played_at: this.now().toISOString(),
    })
  }

  /** End-of-file: heard, with both positions pinned to the duration when it is known. */
  markEof(episodePid: string): void {
    const prev = this.records.get(episodePid)
    if (!prev) return
    const end = prev.duration_s ?? prev.max_position_s
    this.records.set(episodePid, {
      ...prev,
      eof: true,
      last_position_s: end,
      max_position_s: end,
      last_played_at: this.now().toISOString(),
    })
  }

  /**
   * Prune, then write IN PLACE. Warns on any failure, never throws.
   *
   * Deliberately not temp + rename: in production the path is a single-file
   * bind mount (`Volume=/var/lib/radiobox/episode-memory.json:/app/…`), and a
   * bind mount is bound to the inode. An atomic rename swaps the inode and
   * silently detaches the container's view from the host file — the write
   * "succeeds", the host file stays `{}`, and every restart forgets everything
   * (seen on the dev VM, 2026-09-11; same trap `catalog/directory.ts`
   * documents for the catalog snapshot). A torn in-place write is graceful:
   * `load()` treats unparseable JSON as empty and warns.
   */
  save(): void {
    this.prune()
    try {
      writeFileSync(this.path, JSON.stringify(Object.fromEntries(this.records), null, 2))
    } catch (err) {
      this.logger.warn({ path: this.path, err: String(err) }, 'episode memory write failed')
    }
  }

  /**
   * The derived facts the rest of the system consumes. Absent record →
   * nothing heard, nothing to resume, never played.
   *
   * `last_played_at` is passed through verbatim from the record (RFC 3339, as
   * written by `Date#toISOString`); it is the resolver-side cursor for
   * relative episode stepping (design Decision 2), which is why it comes from
   * the persisted memory rather than the live player state.
   */
  flags(episodePid: string): { heard: boolean; resume_from_s: number | null; last_played_at: string | null } {
    const rec = this.records.get(episodePid)
    if (!rec) return { heard: false, resume_from_s: null, last_played_at: null }
    return {
      heard: deriveHeard(rec),
      resume_from_s: deriveResumeFrom(rec),
      last_played_at: rec.last_played_at ?? null,
    }
  }

  private prune(): void {
    const cutoff = this.now().getTime() - PRUNE_AFTER_MS
    for (const [pid, rec] of this.records) {
      const at = Date.parse(rec.last_played_at)
      if (Number.isFinite(at) && at < cutoff) this.records.delete(pid)
    }
  }
}
