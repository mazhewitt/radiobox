import { ResolverError } from './types.js'
import type { VpnReadiness } from './vpn.js'

/** Throw `vpn_unavailable` (503) unless the resolver egresses via a UK endpoint. */
export async function ensureVpnReady(getVpnReadiness: () => Promise<VpnReadiness>): Promise<void> {
  const vpn = await getVpnReadiness()
  if (!vpn.connected || vpn.detected_country !== 'GB') {
    throw new ResolverError('vpn_unavailable', 503, 'Resolver VPN is not connected to a UK endpoint')
  }
}
