## ADDED Requirements

### Requirement: The deploy-time gluetun health gate recovers a wedge instead of hard-failing

The canonical deployment automation's gluetun readiness gate SHALL attempt recovery before failing the deploy. (The gate is the `Wait for Gluetun health endpoint` step that polls gluetun's control-server health after restarting the container.) On timeout, it SHALL perform a single container recreate
(`systemctl restart radiobox-gluetun`, whose `ExecStartPre` rebuilds the `bbc`
netns) and re-wait. A gluetun that remains degraded after the recovery attempt
SHALL surface as a warning rather than aborting an otherwise-successful deploy
(`failed=1`), because the rest of the stack deploys correctly without a warm
tunnel and only the BBC UK-egress tier is affected, which degrades gracefully.

#### Scenario: Transient gluetun wedge during deploy is recovered automatically

- **WHEN** the deploy restarts gluetun into a wedged state (e.g. a route-add conflict) and the readiness gate's first wait window times out
- **THEN** the deploy recreates the gluetun container once and re-waits for the control-server health endpoint
- **AND** if gluetun becomes healthy, the deploy continues to completion without operator intervention

#### Scenario: Persistently degraded gluetun does not abort an otherwise-good deploy

- **WHEN** gluetun is still degraded after the deploy's recovery attempt (e.g. an upstream VPN-server outage)
- **THEN** the deploy reports the degraded gluetun as a warning, not a failed task
- **AND** the remaining stack (env, quadlets, audio stack, non-BBC services) is left fully deployed and active
