## MODIFIED Requirements

### Requirement: Help content lives beside the capability it describes

Each skill that offers help SHALL contribute its help content (topic, subtopics, authored spoken text, example phrasings) through the same skill-registration seam that contributes its prompt fragment, so the help surface is assembled from registered skills and cannot drift from the actual tool surface. A skill with no help content contributes nothing.

#### Scenario: Help topics are assembled from registered skills

- **WHEN** the orchestrator boots and assembles the help skill's topic set
- **THEN** every topic comes from a registered skill's help contribution
- **AND** no topic exists for a capability that is not registered

#### Scenario: The no-route teaching backstop reuses the authored capability categories

- **WHEN** the orchestrator needs the spoken wording for an off-menu request it could not route to any tool
- **THEN** that wording is composed from the same authored capability-category list the voice-help overview speaks, not a forked copy
- **AND** a test fails if it names a category the authored overview does not name
