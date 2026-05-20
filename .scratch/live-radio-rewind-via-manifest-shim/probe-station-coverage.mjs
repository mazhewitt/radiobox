#!/usr/bin/env node
// Throwaway probe for the live-radio-rewind-via-manifest-shim change (task 1.1).
//
// For each BBC live-radio station in the resolver catalog:
//   1. Fetch the master m3u8 from BBC's UK Akamai pool.
//   2. Parse the variant URL (single #EXT-X-STREAM-INF line, then URI).
//   3. Swap `.norewind.` -> `.rewind.` to derive the rewind variant.
//   4. Fetch the rewind variant and count segments (lines ending in `.ts`).
//
// Must run from UK-eligible egress (BBC geo-gates segment+rewind URLs).
// Run inside the gluetun network namespace on UTM, e.g.:
//   podman exec -it radiobox-resolver node /tmp/probe-station-coverage.mjs
// or with `--network=container:radiobox-gluetun`.
//
// Records results in station-coverage.md (sibling file) by writing to stdout
// as a Markdown table — pipe to the file when running.

const STATIONS = [
  'bbc_radio_one',
  'bbc_radio_two',
  'bbc_radio_three',
  'bbc_radio_fourfm',
  'bbc_radio_four_extra',
  'bbc_radio_five_live',
  'bbc_6music',
  'bbc_asian_network',
  'bbc_world_service',
  'bbc_1xtra',
]

const MASTER_BASE =
  'https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/uk/pc_hd_abr_v2/aks'

function parseVariantUrl(masterBody) {
  const lines = masterBody.split('\n').map(l => l.trim()).filter(Boolean)
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].startsWith('#EXT-X-STREAM-INF')) {
      const next = lines[i + 1]
      if (next && !next.startsWith('#')) return next
    }
  }
  return null
}

function countSegments(playlistBody) {
  return playlistBody.split('\n').filter(l => /\.ts(\?|$)/.test(l.trim())).length
}

async function probeStation(stationId) {
  const masterUrl = `${MASTER_BASE}/${stationId}.m3u8`
  let result = {
    stationId,
    masterStatus: null,
    variantUrl: null,
    rewindUrl: null,
    rewindStatus: null,
    rewindSegments: 0,
    note: '',
  }
  try {
    const mr = await fetch(masterUrl)
    result.masterStatus = mr.status
    if (!mr.ok) { result.note = 'master non-2xx'; return result }
    const masterBody = await mr.text()
    const variant = parseVariantUrl(masterBody)
    if (!variant) { result.note = 'no variant URL in master'; return result }
    result.variantUrl = variant
    if (!variant.includes('.norewind.')) {
      result.note = '.norewind. not present in variant URL — unexpected shape'
      return result
    }
    const rewind = variant.replace('.norewind.', '.rewind.')
    result.rewindUrl = rewind
    const rr = await fetch(rewind)
    result.rewindStatus = rr.status
    if (!rr.ok) { result.note = 'rewind non-2xx'; return result }
    const body = await rr.text()
    result.rewindSegments = countSegments(body)
    if (result.rewindSegments < 100) result.note = 'segment count < 100'
    return result
  } catch (err) {
    result.note = `error: ${err.message ?? String(err)}`
    return result
  }
}

;(async () => {
  const results = []
  for (const s of STATIONS) {
    process.stderr.write(`probing ${s}...\n`)
    results.push(await probeStation(s))
  }
  // Markdown output.
  const now = new Date().toISOString()
  console.log(`# Station coverage: \`.norewind\` → \`.rewind\` swap`)
  console.log('')
  console.log(`Generated: ${now}`)
  console.log('')
  console.log('| Station ID | Master | Variant has `.norewind.` | Rewind HTTP | Segments | Rewind-capable | Note |')
  console.log('|---|---|---|---|---|---|---|')
  for (const r of results) {
    const variantOk = r.variantUrl?.includes('.norewind.') ? 'yes' : 'no'
    const capable = r.rewindStatus === 200 && r.rewindSegments >= 100 ? '**yes**' : 'no'
    console.log(`| \`${r.stationId}\` | ${r.masterStatus ?? '-'} | ${variantOk} | ${r.rewindStatus ?? '-'} | ${r.rewindSegments} | ${capable} | ${r.note || ''} |`)
  }
  console.log('')
  console.log('## Stations without rewind support')
  const without = results.filter(r => !(r.rewindStatus === 200 && r.rewindSegments >= 100))
  if (without.length === 0) {
    console.log('_(none — every station in the catalog accepts the swap and returns ≥100 segments.)_')
  } else {
    for (const r of without) {
      console.log(`- \`${r.stationId}\` — ${r.note || `rewind status=${r.rewindStatus}, segments=${r.rewindSegments}`}`)
    }
  }
})()
