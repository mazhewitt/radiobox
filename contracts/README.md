# Contract fixtures

`contracts/resolver/<route>/<case>.json` holds one orchestrator-facing
resolver response body per case, in plain pretty JSON with a trailing
newline.

These files are **generated**, never hand-edited. They are written by
`resolver/tests/contract/routes.contract.test.ts`, which runs the real
Fastify handlers against the resolver's test fakes:

    cd resolver && npx vitest run tests/contract -u

They are read by the orchestrator's Rust tests (`resolve::contracts`), which
deserialise every file into the types the orchestrator models — so a resolver
response change shows up here as a reviewable diff first, and as a red cargo
test second. `make test-contracts` runs both sides.
