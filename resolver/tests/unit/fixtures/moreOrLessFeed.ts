/**
 * A synthetic More or Less RSS feed for the episode-listing tests, modelled on
 * the real feed: interleaved Radio 4 (`m0…`, 28 min), World Service (`w3ct…`,
 * 9 min) and bonus (`p0…`, 6 min) items, newest first, long enough (> 55
 * items) to prove the cap-50 rule.
 */
export interface FixtureItem {
  pid: string
  title: string
  subtitle: string
  pubDate: string
  duration: string
  /** Raw `<description>` markup; omitted on the odd-indexed items so the
   *  listing's `description: null` case has a fixture. */
  description?: string
}

const STRANDS: Array<{ prefix: string; duration: string; label: string }> = [
  { prefix: 'm0', duration: '28:00', label: 'Radio 4' },
  { prefix: 'w3ct', duration: '9:00', label: 'World Service' },
  { prefix: 'p0', duration: '6:00', label: 'Bonus' },
  { prefix: 'm0', duration: '28:00', label: 'Radio 4' },
]

/** 60 items, newest first, cycling the four strands. */
export function fixtureItems(count = 60): FixtureItem[] {
  const items: FixtureItem[] = []
  for (let i = 0; i < count; i++) {
    const strand = STRANDS[i % STRANDS.length]
    const suffix = String(i).padStart(2, '0')
    const pid =
      strand.prefix === 'w3ct' ? `w3ct00${suffix}` : `${strand.prefix}00zz${suffix}`
    const day = new Date(Date.UTC(2026, 0, 1) - i * 86400000)
    items.push({
      pid,
      title: `${strand.label} episode ${i}`,
      subtitle: `Subtitle ${i}`,
      pubDate: day.toUTCString(),
      duration: strand.duration,
      description:
        i % 2 === 0
          ? `<p>Episode ${i} looks at  card shuffles &amp; <b>statistics</b>.</p>`
          : undefined,
    })
  }
  return items
}

export function fixtureRss(items: FixtureItem[] = fixtureItems()): string {
  const body = items
    .map(
      (it) => `    <item>
      <title>${it.title}</title>
      <itunes:subtitle>${it.subtitle}</itunes:subtitle>
${it.description === undefined ? '' : `      <description><![CDATA[${it.description}]]></description>\n`}\
      <guid>urn:bbc:podcast:${it.pid}</guid>
      <pubDate>${it.pubDate}</pubDate>
      <itunes:duration>${it.duration}</itunes:duration>
      <enclosure url="https://example.invalid/${it.pid}.mp3" type="audio/mpeg" length="1"/>
    </item>`,
    )
    .join('\n')
  return `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
  <channel>
    <title>More or Less</title>
${body}
  </channel>
</rss>`
}
