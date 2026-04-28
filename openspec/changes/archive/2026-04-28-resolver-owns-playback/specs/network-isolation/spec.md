## REMOVED Requirements

### Requirement: Daily-driver SOCKS path remains usable from the laptop

**Reason**: The slice-2 SOCKS shim was the daily-driver crutch that kept laptop-side `LocalMpv` playback alive after root `nordlynxd` was removed. Slice 7 retires `LocalMpv` (and the `RADIOBOX_PLAYBACK_TARGET=local` selector with it). Audio playback now happens inside the resolver container on the VM, where the cookie jar and Gluetun-tunnelled egress already live. The bbc-side SOCKS proxy and the laptop-side `ssh -L`-wrapped invocation have no remaining callers.

**Migration**: Operators who previously ran `radiobox play radio4` with `RADIOBOX_PLAYBACK_TARGET=local` and an `ssh -L 1080:localhost:1080` tunnel SHALL drop both the env var and the tunnel. `radiobox play radio4` from the laptop now drives the orchestrator, which delegates to the resolver, which spawns mpv inside its own container — no laptop-side audio path. Any laptop-side `ssh -L` wrapper script SHALL be deleted from the repo by the slice-7 implementation. The bbc-side microsocks service (`radiobox-bbc-socks.service`) is intentionally retained: it serves as the SOCKS egress path for the `/resolve` debug side-door's Tier 2 MediaSelector calls from within the bbc netns. Its retirement is deferred to when `/resolve` itself is fully deprecated (post slice-7).
