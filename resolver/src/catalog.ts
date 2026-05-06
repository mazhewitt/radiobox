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

function normalizeStation(name: string): string {
  return name.toLowerCase().replace(/\s+/g, '')
}

export function resolveStationId(name: string): string | null {
  return STATIONS[normalizeStation(name)] ?? null
}
