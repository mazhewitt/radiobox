## 1. Command model (trait widening)

- [x] 1.1 Define `LightCommand` (On / Off / Set { color: Option<ColorTarget>, brightness: Option<u8> }) and `ColorTarget` (Xy / Mirek / Scene) in `control_lights`
- [x] 1.2 Change `LightZone::set(&self, on: bool)` → `set(&self, cmd: LightCommand)`; update `ZoneOutcome`/`DeviceError` callers
- [x] 1.3 Port existing on/off call sites to `LightCommand::On`/`Off`; keep all current on/off tests green

## 2. Colour resolution module (deterministic)

- [x] 2.1 Add W3C/CSS named-colour table (name → sRGB hex) and sRGB→linear→XYZ→xy conversion (Hue documented gamut)
- [x] 2.2 Unit-test xy conversion against anchor colours (sea green `#2E8B57`, violet `#EE82EE`)
- [x] 2.3 Add white-tone table (word → mirek + default brightness): candlelight≈500/20%, moonlight≈250/35%
- [x] 2.4 Add scene preset table (word → mirek/xy + brightness, optional dynamic flag): dim evening≈400/10%, party mode loop/80%
- [x] 2.5 Add per-colour perceived-intensity brightness adjustment (50% default; dim colours e.g. violet ≈40%)
- [x] 2.6 Resolver entry point: classify a `<description>` into named-colour / white-tone / scene / none and emit a resolved `LightCommand::Set`

## 3. Description parser (verbosity + conflict)

- [x] 3.1 Trim conversational filler to resolvable slots (colour/white/scene + brightness modifier)
- [x] 3.2 Conflict rule: colour/white noun beats contradicting adjective ("cold amber" → amber)
- [x] 3.3 Produce the canonical description string used in the spoken confirmation
- [x] 3.4 Tests: "really bright warm white because we are eating" → bright warm white; "cold amber" → amber

## 4. Hue backend

- [x] 4.1 Build the grouped_light PUT body from `LightCommand` (always `on`; add `color.xy` / `color_temperature.mirek` / `dimming.brightness` as resolved)
- [x] 4.2 Colour command implies on (single PUT switches an off zone on)
- [x] 4.3 Tests: named-colour body, white-tone body, off body (wiremock as existing hue.rs tests)

## 5. Shelly polite refusal

- [x] 5.1 Backend capability check: colour/scene command on a non-colour backend returns "unsupported" with no state change
- [x] 5.2 Orchestrator speaks the refusal ("the {zone} lights can't change colour"); on/off on Shelly unaffected
- [x] 5.3 Tests: colour→Shelly leaves relays untouched; on/off→Shelly still toggles

## 6. Routing, tool surface, confirmation

- [x] 6.1 Add `description` (+ optional `brightness`) slot to the lights tool def in `skill_prompts.rs`
- [x] 6.2 Routing claim regex fires on colour/scene-only phrasings ("balcony lights purple") with no on/off word
- [x] 6.3 Unresolvable description does NOT claim (falls through to aggregator)
- [x] 6.4 Fixed spoken confirmation `"Setting the {zone} lights to {canonical-description}."` via Piper (canonical zone + resolved description)

## 7. All Hue rooms

- [x] 7.1 Confirm N-zone YAML supports lowercase canonical name + aliases per Hue zone; add any missing canonicalisation
- [x] 7.2 `make list-hue-zones`: emit a paste-ready YAML skeleton from the bridge discovery table
- [x] 7.3 Smoke: add one new room (e.g. `study`) to config, resolve "study lights off", confirm canonical name spoken

## 8. Degrade-on-boot + self-heal

- [x] 8.1 Hue unreachable at boot + no cache → register Hue zones inactive, warn (name bridge + pairing tool), bind HTTP listener (no abort)
- [x] 8.2 Keep fatal: malformed YAML, ambiguous name, 4xx auth during discovery
- [x] 8.3 Periodic re-discovery while Hue is degraded-disabled; activate zones when the bridge returns (no restart)
- [x] 8.4 Tests: no-cache-unreachable boots degraded + binds; later discovery activates zones; 4xx stays fatal

## 9. app_key lifecycle (SOPS / Ansible / tooling)

- [ ] 9.1 Add `{app_key, bridge_ip}` to the Pi SOPS inventory — **operator step**: needs the real app_key + the SOPS decryption key (cannot be fabricated). Run `make rotate-hue` (or the manual `sops set` in the runbook).
- [x] 9.2 Ansible lights task renders the app_key JSON (mode 0640, root) when present; no-op + non-destructive when absent
- [x] 9.3 `make rotate-hue`: run pair flow, update SOPS entry behind operator confirmation
- [x] 9.4 `docs/runbooks/hue-rekey.md`: re-pair → SOPS-update → redeploy recipe

## 10. Integration, deploy, cleanup

- [x] 10.1 `make test-local` (passed: Rust workspace + 299 TS resolver + Python + xvf gate). `make test-all` (UTM leg) — **deferred to user**: needs the UTM VM.
- [ ] 10.2 Deploy UTM: smoke colour, white-tone, scene, refusal, new room; then Pi — **deferred to user** (needs UTM/Pi)
- [x] 10.3 Delete the four promoted `.scratch/` lighting issue dirs
- [ ] 10.4 Run `/opsx:verify`; update `light-control` / `pi-deployment` specs on archive — **archive-time step**
