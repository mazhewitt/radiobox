// Local probe: open BBC Sounds Radio 1 in a real Chromium with a persistent
// profile, log every audio-relevant URL it requests with its headers. The
// goal is to find the actual stream URL pattern Safari uses (manifest, init
// segment, media segments, MediaSelector) so we can replicate it in the
// resolver's tier-2 path.
//
// Run from /Users/mazdahewitt/projects/Radiobox/resolver:
//   node scripts/capture-bbc-radio1.mjs
//
// First run: a Chromium opens, you sign in with BBC ID and click Play. State
// is persisted to .bbc-profile/ so subsequent runs skip the sign-in.
// The script keeps logging until you Ctrl-C it.

import { chromium } from 'playwright'
import { existsSync, mkdirSync } from 'node:fs'

const TARGET = 'https://www.bbc.co.uk/sounds/play/live/bbc_radio_one'
const PROFILE_DIR = '.bbc-profile'

if (!existsSync(PROFILE_DIR)) mkdirSync(PROFILE_DIR)

const ctx = await chromium.launchPersistentContext(PROFILE_DIR, {
  headless: false,
  // Match Safari's UA reasonably so BBC behaves the same as the user's session
  userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15',
})
const page = ctx.pages()[0] ?? (await ctx.newPage())

// Capture every non-static request that has any chance of being involved
// in token issuance / MediaSelector. We need to find what mints the JWT
// the BBC Sounds web player attaches to MediaSelector — keep it broad.
const interesting = (url) => {
  if (/\.(png|jpg|jpeg|webp|svg|gif|woff2?|ttf|otf|css|ico)(\?|$)/i.test(url)) return false
  // Drop high-volume static / analytics / asset hosts unless the URL itself
  // has an auth-flavoured keyword.
  const noisy = /static\.files\.bbci\.co\.uk|fonts\.bbci\.co\.uk|reverb|optimizely|dotmetrics|hit\.xiti|cookie-banner|emp\/.*\.js$/.test(url)
  const hasAuthSignal = /auth|token|jwt|session|policies|userinfo/.test(url)
  if (noisy && !hasAuthSignal) return false
  return true
}

const seen = new Set()
page.on('request', (req) => {
  const url = req.url()
  if (!interesting(url)) return
  const key = url.split('?')[0]
  if (seen.has(key)) {
    // Still print full URL once, in case the query string has the token
    if (!seen.has(url)) {
      seen.add(url)
      console.log('[REQ-Q]', req.method(), url)
    }
    return
  }
  seen.add(key)
  seen.add(url)
  const headers = req.headers()
  console.log('[REQ]', req.method(), url)
  for (const h of ['user-agent', 'origin', 'referer', 'authorization', 'cookie', 'accept-encoding']) {
    if (headers[h]) console.log('   ', h + ':', headers[h].slice(0, 240))
  }
})
page.on('response', async (res) => {
  const url = res.url()
  if (!/mediaselector/i.test(url)) return
  try {
    const body = await res.text()
    console.log('[RESP]', res.status(), url)
    console.log(body.slice(0, 1800))
  } catch {}
})

console.log('navigating to', TARGET)
console.log('-----')
console.log('SIGN IN to BBC ID if asked, then click PLAY on the page.')
console.log('I will keep logging audio requests until you Ctrl-C.')
console.log('-----')
await page.goto(TARGET, { waitUntil: 'domcontentloaded' })

// Just stay open; user drives the page interactively.
await new Promise(() => {})
