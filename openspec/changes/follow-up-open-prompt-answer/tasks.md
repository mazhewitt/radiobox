## 1. Implementation

- [x] 1.1 `decide_command_arm` gains `AnswerOpenPrompt` (rule 1) and `FailAloud` (rule 2); unit tests
- [x] 1.2 Executor re-enters `pending.skill` with the framed request; acted-on failures are voiced
- [x] 1.3 `/listen` follow-up tests: incident reply, full command, other skill, not found, no tool, cross-talk, pre-checks, closed prompts
- [ ] 1.4 After Pi deploy: "Hey Jarvis, play." → "From Our Own Correspondent." plays; a made-up name → spoken failure
