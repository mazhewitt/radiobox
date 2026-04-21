## MODIFIED Requirements

### Requirement: Local mpv target proxies UK-geo content through SOCKS when required

The `LocalMpv` target SHALL decide per-URL whether to route through the `SOCKS_PROXY` tunnel based on a HEAD pre-flight, and pass `--http-proxy=<socks>` to mpv whenever direct access is not successful.

#### Scenario: URL is reachable directly
- **WHEN** the target is `LocalMpv`
- **AND** a HEAD on the resolved URL returns 2xx or 3xx without a proxy
- **THEN** the orchestrator spawns `mpv --no-video <url>` with no proxy flags

#### Scenario: URL is not reachable directly and SOCKS proxy is available
- **WHEN** the target is `LocalMpv`
- **AND** a direct HEAD on the resolved URL returns a non-2xx/3xx status
- **AND** `SOCKS_PROXY` is set
- **THEN** the orchestrator spawns `mpv --no-video --http-proxy=$SOCKS_PROXY <url>`

#### Scenario: URL is not reachable directly and SOCKS proxy is not available
- **WHEN** the target is `LocalMpv`
- **AND** a direct HEAD on the resolved URL returns a non-2xx/3xx status
- **AND** `SOCKS_PROXY` is not set
- **THEN** the orchestrator returns an error naming the URL and suggesting `SOCKS_PROXY=socks5://localhost:1080` with a hint about the SSH tunnel
