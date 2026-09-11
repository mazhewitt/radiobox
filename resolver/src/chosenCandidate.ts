/**
 * The chosen-candidate surface shared by `POST /resolve/chosen` and
 * `POST /play/chosen`. Both endpoints take the same body (one candidate
 * exactly as `/resolve/candidates` emitted it, plus an optional
 * `episode_pid`) and run the same resolution step; they differ only in what
 * they do with the `Resolved` afterwards. Keeping the schema and the step in
 * one place is what stops the two bodies drifting apart — see
 * openspec/changes/bbc-episode-navigation/design.md decision 8.
 */
import type { Candidate } from './resolver/vpidExtraction.js'
import type { Resolver } from './resolver/index.js'
import type { Resolved } from './types.js'

/** BBC pid: 6–12 lowercase alphanumerics (e.g. `m001abcd`, `b006qshd`). */
export const EPISODE_PID_PATTERN = '^[a-z0-9]{6,12}$'

export const CHOSEN_CANDIDATE_BODY_SCHEMA = {
  type: 'object',
  required: ['programme_id', 'title', 'href'],
  additionalProperties: false,
  properties: {
    programme_id: { type: 'string', minLength: 1 },
    title: { type: 'string', minLength: 1 },
    href: { type: 'string', minLength: 1 },
    source: { type: 'string', enum: ['tier1', 'tier3'] },
    // Canonical score carried on the candidate payload; the orchestrator
    // echoes the whole candidate back, so accept (and ignore) it here.
    score: { type: 'number' },
    // Same reason as `score`, and load-bearing for deploy ordering: both
    // these bodies are `additionalProperties: false`, and the orchestrator
    // posts the WHOLE candidate. An unlisted new field is a 400 on every
    // ranked on-demand turn during a mixed deploy. Accepted and ignored —
    // `phonetic` is an orchestrator-side decision input only.
    phonetic: { type: 'boolean' },
    // Optional: play/resolve a specific episode instead of the newest. Only
    // meaningful on the Tier 1 (RSS) path.
    episode_pid: { type: 'string', pattern: EPISODE_PID_PATTERN },
  },
} as const

export type ChosenCandidateBody = Candidate & { episode_pid?: string }

/**
 * The half of the two handlers that is identical: strip the query-only
 * `episode_pid` off the candidate identity and run the cascade.
 */
export async function resolveChosenCandidate(
  resolver: Resolver,
  body: ChosenCandidateBody,
): Promise<Resolved> {
  const { episode_pid: episodePid, ...candidate } = body
  return await resolver.resolveContent({
    kind: 'audio_candidate',
    candidate: candidate as Candidate,
    ...(episodePid ? { episodePid } : {}),
  })
}
