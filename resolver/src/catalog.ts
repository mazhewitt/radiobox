const STATIONS: Readonly<Record<string, string>> = {
  radio1: 'bbc_radio_one',
  r1: 'bbc_radio_one',
  bbcradio1: 'bbc_radio_one',
  radio2: 'bbc_radio_two',
  r2: 'bbc_radio_two',
  bbcradio2: 'bbc_radio_two',
  radio3: 'bbc_radio_three',
  r3: 'bbc_radio_three',
  bbcradio3: 'bbc_radio_three',
  radio4: 'bbc_radio_fourfm',
  r4: 'bbc_radio_fourfm',
  bbcradio4: 'bbc_radio_fourfm',
  radio4extra: 'bbc_radio_four_extra',
  r4extra: 'bbc_radio_four_extra',
  r4x: 'bbc_radio_four_extra',
  radio5: 'bbc_radio_five_live',
  r5: 'bbc_radio_five_live',
  '5live': 'bbc_radio_five_live',
  radio5live: 'bbc_radio_five_live',
  '6music': 'bbc_6music',
  '6': 'bbc_6music',
  bbcradio6music: 'bbc_6music',
  asiannetwork: 'bbc_asian_network',
  asian: 'bbc_asian_network',
  worldservice: 'bbc_world_service',
  ws: 'bbc_world_service',
  world: 'bbc_world_service',
  radio1xtra: 'bbc_1xtra',
  '1xtra': 'bbc_1xtra',
  bbc_radio_one: 'bbc_radio_one',
  bbc_radio_two: 'bbc_radio_two',
  bbc_radio_three: 'bbc_radio_three',
  bbc_radio_fourfm: 'bbc_radio_fourfm',
  bbc_radio_four_extra: 'bbc_radio_four_extra',
  bbc_radio_five_live: 'bbc_radio_five_live',
  bbc_6music: 'bbc_6music',
  bbc_asian_network: 'bbc_asian_network',
  bbc_world_service: 'bbc_world_service',
  bbc_1xtra: 'bbc_1xtra',
}

// Curated brand allowlist for the Tier 1 RSS short-circuit. Every PID here MUST
// have a working `https://podcasts.files.bbci.co.uk/<pid>.rss` feed, otherwise
// the merged search short-circuits to a candidate that fails at play time.
// Verified live 2026-05-06: entries removed below (today b006qj9z, rest is
// history b006r4wl, more or less b006qshd, FOOC b006qjlq) all 404 on the RSS
// endpoint. They route via Tier 3 ARIA search instead.
const PODCASTS: Readonly<Record<string, string>> = {
  inourtime: 'b006qykl',
  iot: 'b006qykl',
  desertislanddiscs: 'b006qnmr',
  did: 'b006qnmr',
  desertisland: 'b006qnmr',
  womanshour: 'b006qpgr',
  womenshour: 'b006qpgr',
  food: 'b006qnx3',
}

/**
 * Canonical brand titles for curated podcast PIDs. Used by the merged Tier 1 + Tier 3
 * path to build a Tier 1 candidate with a human-readable title for ranker scoring.
 *
 * The PID keys here are the values in PODCASTS, deduped: each key is one curated brand.
 */
const BRAND_LABELS: Readonly<Record<string, string>> = {
  b006qykl: 'In Our Time',
  b006qnmr: 'Desert Island Discs',
  b006qpgr: "Woman's Hour",
  b006qnx3: 'The Food Programme',
}

export function getBrandLabel(programmeId: string): string | null {
  return BRAND_LABELS[programmeId] ?? null
}

function normalizePodcast(name: string): string {
  return name
    .toLowerCase()
    .trim()
    .replace(/^the\s+/, '')
    .replace(/\s+(programme|program|show)$/, '')
    .replace(/[\-\s_'’.,]/g, '')
}

function normalizeStation(name: string): string {
  return name.toLowerCase().replace(/\s+/g, '')
}

export function resolveStationId(name: string): string | null {
  return STATIONS[normalizeStation(name)] ?? null
}

export function resolvePodcastId(name: string): string | null {
  return PODCASTS[normalizePodcast(name)] ?? null
}
