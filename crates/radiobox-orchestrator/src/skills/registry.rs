//! `SkillRegistry` — single source of truth for skill registration.
//!
//! Builds three operational views from per-skill `SkillManifest`s:
//! - `dispatch_list()` — topo-sorted by `before` with stable
//!   registration-order tiebreaking; consumed by `SkillRouter`.
//! - `picker_advertised_ids()` — the ids the picker LLM may emit.
//! - `aggregator_skills_in_order()` — skills whose
//!   `system_prompt_fragment` + `tool_subset` feed `LlmAggregate`, sorted
//!   by `aggregator_order`.
//!
//! Construction enforces the aggregator-safety-net invariant from the
//! `skill-routing` capability spec: a skill that is `picker_advertised`
//! but has `aggregator_order: None` panics at build time. This converts
//! the prior code-review-only convention into a structural guarantee —
//! ASR-degraded turns, picker-invalid-response turns, and the
//! `gemma_text` test-fallback path all fall through to the aggregator,
//! so a picker-advertised skill missing from the aggregator would be a
//! silent routing failure.
//!
//! The fallthrough skill (`LlmFallthroughSkill`) is NOT owned by the
//! registry. Its `LlmAggregate` is built FROM the registry's
//! `aggregator_skills_in_order()` view, so it must be constructed after
//! the registry exists. It lives in the `SkillRouter`'s fallthrough slot
//! instead — `SkillRouter::from_registry(registry, fallthrough)` consumes
//! the registry's dispatch list and pairs it with a caller-built fallthrough.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::BoxedSkill;

/// Built registry. Owns the registered skills; exposes the three derived
/// views as borrows so callers can pass them to `SkillRouter::from_registry`,
/// `with_picker_from_registry`, and `LlmAggregate::from_registry` without
/// cloning.
///
/// The fallthrough skill (`LlmFallthroughSkill`) is NOT owned by the
/// registry — its aggregate is built *from* the registry's
/// `aggregator_skills_in_order()` view, so it must be constructed after
/// the registry exists. It lives in the `SkillRouter`'s fallthrough slot
/// instead.
pub struct SkillRegistry {
    /// Skills in claim-phase dispatch order (toposorted by `before`).
    dispatch: Vec<BoxedSkill>,
    /// Subset of `dispatch` whose manifests have `picker_advertised: true`,
    /// in dispatch order.
    picker_advertised: Vec<&'static str>,
    /// Indices into `dispatch` for skills with `aggregator_order: Some(_)`,
    /// already sorted by that order.
    aggregator_order: Vec<usize>,
}

impl SkillRegistry {
    pub fn builder() -> SkillRegistryBuilder {
        SkillRegistryBuilder::default()
    }

    /// Claim-phase dispatch list — what `SkillRouter::route` walks.
    pub fn dispatch_list(&self) -> &[BoxedSkill] {
        &self.dispatch
    }

    /// Ids of the skills the picker LLM is allowed to return. (The picker
    /// also accepts the fallthrough id; that's wired by the router.)
    pub fn picker_advertised_ids(&self) -> &[&'static str] {
        &self.picker_advertised
    }

    /// Skills contributing `system_prompt_fragment` + `tool_subset` to the
    /// aggregator, sorted by `aggregator_order`. The returned references
    /// point into `dispatch_list()`.
    pub fn aggregator_skills_in_order(&self) -> Vec<&BoxedSkill> {
        self.aggregator_order
            .iter()
            .map(|i| &self.dispatch[*i])
            .collect()
    }

    /// Consume the registry, yielding the dispatch list. Use this when
    /// handing ownership to `SkillRouter::new`. The aggregator and picker
    /// views must be read BEFORE calling this.
    pub fn into_dispatch_list(self) -> Vec<BoxedSkill> {
        self.dispatch
    }
}

#[derive(Default)]
pub struct SkillRegistryBuilder {
    /// Skills in registration order. The toposort emits in this order
    /// when `before` constraints don't force a swap.
    skills: Vec<BoxedSkill>,
}

impl SkillRegistryBuilder {
    pub fn skill(mut self, skill: BoxedSkill) -> Self {
        self.skills.push(skill);
        self
    }

    /// Read-only view of the skills registered so far, in registration
    /// order. Used by `server.rs` to assemble the `HelpCatalog` from the
    /// already-registered skills before registering `HelpSkill` itself
    /// (whose tool schema derives its topic enum from the catalog).
    pub fn skills(&self) -> &[BoxedSkill] {
        &self.skills
    }

    /// Construct the registry, running validation. Panics on:
    /// - duplicate skill ids
    /// - a `before` reference to an unknown id
    /// - a cycle in the `before` graph
    /// - a manifest with `picker_advertised: true` and `aggregator_order: None`
    /// - two skills sharing the same `aggregator_order` position
    ///
    /// These are all boot-time wiring errors — the orchestrator should
    /// refuse to start with a misconfigured registry.
    pub fn build(self) -> SkillRegistry {
        let SkillRegistryBuilder { skills } = self;

        // Duplicate-id check.
        let mut seen_ids: HashSet<&'static str> = HashSet::new();
        for skill in &skills {
            let id = skill.id();
            if !seen_ids.insert(id) {
                panic!("SkillRegistry::build: duplicate skill id `{id}`");
            }
        }

        // Aggregator-safety-net invariant.
        for skill in &skills {
            let m = skill.manifest();
            if m.picker_advertised && m.aggregator_order.is_none() {
                panic!(
                    "SkillRegistry::build: skill `{id}` is picker_advertised but not \
                     aggregator_advertised — violates the aggregator-safety-net invariant \
                     from the skill-routing capability spec (ASR-degraded and picker-failure \
                     paths fall through to the aggregator and must still reach this skill's \
                     tools)",
                    id = skill.id()
                );
            }
        }

        // Validate `before` references.
        let id_to_index: HashMap<&'static str, usize> = skills
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id(), i))
            .collect();
        for skill in &skills {
            for target in skill.manifest().before {
                if !id_to_index.contains_key(*target) {
                    panic!(
                        "SkillRegistry::build: skill `{src}` declares `before: \"{target}\"` \
                         but no skill with that id is registered",
                        src = skill.id(),
                    );
                }
            }
        }

        // Topological sort with stable registration-order tiebreaking.
        // Edge "src before target" means src MUST come before target in
        // dispatch order — i.e. src is a predecessor of target. Kahn's
        // algorithm: at each step, pick the not-yet-emitted node with no
        // unmet predecessors, choosing the lowest registration index on
        // ties.
        let n = skills.len();
        let mut indegree: Vec<usize> = vec![0; n];
        let mut successors: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (src_idx, skill) in skills.iter().enumerate() {
            for target in skill.manifest().before {
                let tgt_idx = id_to_index[target];
                successors[src_idx].push(tgt_idx);
                indegree[tgt_idx] += 1;
            }
        }
        let mut ready: BTreeSet<usize> = (0..n).filter(|i| indegree[*i] == 0).collect();
        let mut emit_order: Vec<usize> = Vec::with_capacity(n);
        while let Some(&next) = ready.iter().next() {
            ready.remove(&next);
            emit_order.push(next);
            for &tgt in &successors[next] {
                indegree[tgt] -= 1;
                if indegree[tgt] == 0 {
                    ready.insert(tgt);
                }
            }
        }
        if emit_order.len() != n {
            // Build a useful cycle-detection message.
            let stuck: Vec<&'static str> = (0..n)
                .filter(|i| indegree[*i] > 0)
                .map(|i| skills[i].id())
                .collect();
            panic!(
                "SkillRegistry::build: cycle in `before` constraints involving skills {:?}",
                stuck
            );
        }

        // Reorder skills into dispatch order.
        let mut taken: Vec<Option<BoxedSkill>> = skills.into_iter().map(Some).collect();
        let mut dispatch: Vec<BoxedSkill> = Vec::with_capacity(n);
        for idx in &emit_order {
            dispatch.push(taken[*idx].take().expect("each index emitted once"));
        }

        // Derive picker-advertised id list (in dispatch order).
        let picker_advertised: Vec<&'static str> = dispatch
            .iter()
            .filter(|s| s.manifest().picker_advertised)
            .map(|s| s.id())
            .collect();

        // Derive aggregator-ordered index list.
        let mut aggregator: Vec<(u32, usize)> = dispatch
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.manifest().aggregator_order.map(|o| (o, i)))
            .collect();
        aggregator.sort_by_key(|(order, _)| *order);
        // Reject duplicate aggregator_order positions — they would make
        // the prompt-assembly order ambiguous.
        for window in aggregator.windows(2) {
            if window[0].0 == window[1].0 {
                let a = dispatch[window[0].1].id();
                let b = dispatch[window[1].1].id();
                panic!(
                    "SkillRegistry::build: skills `{a}` and `{b}` share aggregator_order = {} — \
                     positions must be unique",
                    window[0].0
                );
            }
        }
        let aggregator_order: Vec<usize> = aggregator.into_iter().map(|(_, i)| i).collect();

        SkillRegistry {
            dispatch,
            picker_advertised,
            aggregator_order,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use radiobox_voice::skill::{Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance};

    use crate::skills::OrchestratorContext;

    /// Fixture skill whose manifest is supplied at construction. Used to
    /// build registries in tests without hauling in real skill modules.
    struct FixtureSkill {
        id: &'static str,
        manifest: &'static SkillManifest,
    }

    #[async_trait]
    impl Skill<OrchestratorContext> for FixtureSkill {
        fn id(&self) -> &'static str {
            self.id
        }
        fn manifest(&self) -> &'static SkillManifest {
            self.manifest
        }
        async fn try_dispatch(
            &self,
            _ctx: &OrchestratorContext,
            _utt: &Utterance,
        ) -> Option<Result<SkillOutcome, SkillFailure>> {
            None
        }
    }

    fn fixture(id: &'static str, manifest: &'static SkillManifest) -> BoxedSkill {
        Box::new(FixtureSkill { id, manifest })
    }

    #[test]
    fn topological_sort_orders_before_constraints() {
        // Register C, A, B in that order with `A before B`, `A before C`.
        // Expected dispatch order: A, C, B — A first (its `before`
        // constraints push B and C past it), then C (registered before
        // B), then B.
        static MA: SkillManifest = SkillManifest {
            claims_via_regex: true,
            picker_advertised: false,
            aggregator_order: Some(0),
            before: &["b", "c"],
        };
        static MB: SkillManifest = SkillManifest {
            claims_via_regex: true,
            picker_advertised: false,
            aggregator_order: Some(1),
            before: &[],
        };
        static MC: SkillManifest = SkillManifest {
            claims_via_regex: true,
            picker_advertised: false,
            aggregator_order: Some(2),
            before: &[],
        };
        let registry = SkillRegistry::builder()
            .skill(fixture("c", &MC))
            .skill(fixture("a", &MA))
            .skill(fixture("b", &MB))
            .build();
        let ids: Vec<&'static str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
        assert_eq!(ids, vec!["a", "c", "b"]);
    }

    #[test]
    #[should_panic(expected = "no skill with that id is registered")]
    fn unknown_before_reference_panics() {
        static M: SkillManifest = SkillManifest {
            claims_via_regex: true,
            picker_advertised: false,
            aggregator_order: Some(0),
            before: &["does-not-exist"],
        };
        let _ = SkillRegistry::builder().skill(fixture("a", &M)).build();
    }

    #[test]
    #[should_panic(expected = "cycle in `before` constraints")]
    fn cycle_panics() {
        static MA: SkillManifest = SkillManifest {
            claims_via_regex: true,
            picker_advertised: false,
            aggregator_order: Some(0),
            before: &["b"],
        };
        static MB: SkillManifest = SkillManifest {
            claims_via_regex: true,
            picker_advertised: false,
            aggregator_order: Some(1),
            before: &["a"],
        };
        let _ = SkillRegistry::builder()
            .skill(fixture("a", &MA))
            .skill(fixture("b", &MB))
            .build();
    }

    #[test]
    #[should_panic(expected = "picker_advertised but not aggregator_advertised")]
    fn picker_advertised_without_aggregator_panics_named() {
        static M: SkillManifest = SkillManifest {
            claims_via_regex: false,
            picker_advertised: true,
            aggregator_order: None,
            before: &[],
        };
        let _ = SkillRegistry::builder()
            .skill(fixture("weather", &M))
            .build();
    }

    // spec: skill-routing/a-picker-advertised-skill-with-an-aggregator-slot-validates-cleanly
    #[test]
    fn picker_advertised_with_aggregator_validates() {
        static M: SkillManifest = SkillManifest {
            claims_via_regex: false,
            picker_advertised: true,
            aggregator_order: Some(0),
            before: &[],
        };
        let registry = SkillRegistry::builder()
            .skill(fixture("weather", &M))
            .build();
        assert_eq!(registry.picker_advertised_ids(), &["weather"]);
        assert_eq!(registry.aggregator_skills_in_order().len(), 1);
    }
}
