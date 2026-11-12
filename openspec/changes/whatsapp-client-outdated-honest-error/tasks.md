## 1. Implementation

- [x] 1.1 Bridge `/api/health` `reason` (radiobox_health.go + patch hunk + Containerfile COPY + Go tests)
- [x] 1.2 Orchestrator parses `reason`, failure-path health read, `outdated` outcome + `SkillFailureKind::WhatsAppOutdated`
- [x] 1.3 `/health` whatsapp block reports the bridge's reason
- [ ] 1.4 Pi deploy from a clean workspace (human)
