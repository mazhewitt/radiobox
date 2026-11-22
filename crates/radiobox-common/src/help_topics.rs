//! Human-authored voice-help content (`voice-help` capability).
//!
//! Zero-trust core: Gemma only *selects* a `(topic, subtopic)` pair via the
//! `help` tool; everything spoken comes verbatim from the authored text in
//! this module. Content lives here (beside the prompt fragments in
//! [`crate::skill_prompts`]) so the corpus-replay / closed-loop harnesses in
//! `radiobox-voice` can reach it, while each orchestrator skill re-exports
//! its own topic through `Skill::help_fragment()` — the registration seam
//! that keeps the help surface from drifting off the tool surface.
//!
//! Authoring rules (spec: "Taught phrasings must parse"):
//! - every quoted phrasing MUST parse through the real aggregator to
//!   `expected_tool` — enforced offline by the doc-shape tests below and
//!   live by `radiobox-voice/tests/help_closed_loop.rs`;
//! - keep each subtopic to ~2 sentences + 1–2 example phrasings;
//! - until the multi-timer intent surface lands
//!   (`.scratch/timer-improvements/05`), the timers `multiple` subtopic may
//!   ONLY teach "set a NEW timer …" — "another timer" phrasings silently
//!   parse to `extend_timer` (caught by the 01 spike's closed-loop run).

/// One example phrasing taught to the user, with the tool the real intent
/// extractor is expected to produce for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpPhrasing {
    pub phrase: &'static str,
    pub expected_tool: &'static str,
}

/// One authored answer within a topic. `id` is what the model may select
/// as `subtopic`; every topic MUST include an `id: "basics"` subtopic —
/// it doubles as the nearest-subtopic fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpSubtopic {
    pub id: &'static str,
    pub spoken: &'static str,
    pub phrasings: &'static [HelpPhrasing],
}

/// One skill's help contribution: a topic id plus its authored subtopics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpTopic {
    pub id: &'static str,
    pub subtopics: &'static [HelpSubtopic],
}

impl HelpTopic {
    pub fn subtopic(&self, id: &str) -> Option<&'static HelpSubtopic> {
        self.subtopics.iter().find(|s| s.id == id)
    }

    /// The nearest-subtopic fallback answer. Doc-shape tests guarantee a
    /// `basics` subtopic exists on every topic.
    pub fn basics(&self) -> &'static HelpSubtopic {
        self.subtopic("basics").unwrap_or(&self.subtopics[0])
    }
}

/// The capability categories the spoken help surface names, in the order the
/// overview names them. Single source of truth for BOTH the authored
/// [`OVERVIEW`] (which expands each into a full phrase) and the short no-route
/// teaching backstop ([`no_route_teaching`]) — a doc-shape test asserts every
/// entry here appears verbatim in `OVERVIEW`, so the two cannot drift.
pub const CATEGORIES: &[&str] = &[
    "radio and podcasts",
    "music",
    "timers",
    "weather",
    "the shopping list",
    "maths",
    "the lights",
];

/// The spoken backstop for a confident-wake turn the LLM could not route to
/// any tool (`.scratch/voice-help/04-no-route-teaching-backstop.md`): tell the
/// user this is off-menu, name the categories that ARE on the menu, and invite
/// the capability question — instead of the old "Sorry, I didn't get that.",
/// which sounded like a mishearing and made people repeat themselves louder.
///
/// Composed from [`CATEGORIES`] so a category can never be present in the
/// overview and missing here. Deliberately ≤ 30 words: it is spoken on a path
/// that may fire on a marginal wake, so it must stay brief.
pub fn no_route_teaching() -> String {
    let list = match CATEGORIES {
        [] => String::new(),
        [only] => (*only).to_string(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    };
    format!("I can't do that. I can help with {list}. Ask me what I can do.")
}

/// Category-level overview for a bare "what can you do?". ~15 s spoken;
/// names capability categories, never the tool list, and ends with the
/// teaching invitation.
pub const OVERVIEW: &str = "I can play BBC radio and podcasts, play music on Spotify, set kitchen \
     timers, tell you the weather, keep the shopping list, do maths and \
     conversions, and control the lights. Ask me 'how do timers work' — or \
     the same about music, weather, shopping, maths or lights — to hear more.";

// ── Timers (owned by TimerSkill) ────────────────────────────────────────
// Authored from the 01 spike's eval doc (.scratch/voice-help/eval/
// timer_help_doc.md), which passed 10/10 closed-loop fidelity.

pub static TIMERS: HelpTopic = HelpTopic {
    id: "timers",
    subtopics: &[
        HelpSubtopic {
            id: "basics",
            spoken: "You can set a kitchen timer by saying 'set a timer for ten minutes' \
                     or 'set a half hour timer'. I'll play a chime when it finishes.",
            phrasings: &[
                HelpPhrasing {
                    phrase: "set a timer for ten minutes",
                    expected_tool: "start_timer",
                },
                HelpPhrasing {
                    phrase: "set a half hour timer",
                    expected_tool: "start_timer",
                },
            ],
        },
        HelpSubtopic {
            id: "multiple",
            spoken: "You can run more than one timer at the same time — just ask again \
                     while one is running: say 'set a new timer for five minutes'. \
                     Naming timers by voice isn't supported yet.",
            phrasings: &[HelpPhrasing {
                phrase: "set a new timer for five minutes",
                expected_tool: "start_timer",
            }],
        },
        HelpSubtopic {
            id: "manage",
            spoken: "Say 'add five minutes to the timer' to give it more time, 'pause the \
                     timer' to hold it, and 'cancel the timer' to stop it. Ask 'how much \
                     time is left' to check on it.",
            phrasings: &[
                HelpPhrasing {
                    phrase: "add five minutes to the timer",
                    expected_tool: "extend_timer",
                },
                HelpPhrasing {
                    phrase: "pause the timer",
                    expected_tool: "pause_timer",
                },
                HelpPhrasing {
                    phrase: "cancel the timer",
                    expected_tool: "cancel_timer",
                },
                HelpPhrasing {
                    phrase: "how much time is left",
                    expected_tool: "query_timer",
                },
            ],
        },
    ],
};

// ── Music & radio (owned by BbcSkill) ───────────────────────────────────

pub static MUSIC: HelpTopic = HelpTopic {
    id: "music",
    subtopics: &[HelpSubtopic {
        id: "basics",
        spoken: "Say 'play radio 4' for live BBC radio, or name a programme, like 'play \
                 desert island discs'. For music, name it with Spotify — 'play the \
                 beatles on spotify'.",
        phrasings: &[
            HelpPhrasing {
                phrase: "play radio 4",
                expected_tool: "play_live_radio",
            },
            HelpPhrasing {
                phrase: "play desert island discs",
                expected_tool: "play_audio",
            },
            HelpPhrasing {
                phrase: "play the beatles on spotify",
                expected_tool: "play_spotify",
            },
        ],
    }],
};

// ── Weather (owned by WeatherSkill) ─────────────────────────────────────

pub static WEATHER: HelpTopic = HelpTopic {
    id: "weather",
    subtopics: &[HelpSubtopic {
        id: "basics",
        spoken: "Ask 'what's the weather today' or 'what's the weather tomorrow'. You \
                 can also name a place, like 'what's the weather in Zurich'.",
        phrasings: &[
            HelpPhrasing {
                phrase: "what's the weather today",
                expected_tool: "weather_query",
            },
            HelpPhrasing {
                phrase: "what's the weather tomorrow",
                expected_tool: "weather_query",
            },
        ],
    }],
};

// ── Shopping list (owned by ShoppingListSkill) ──────────────────────────

pub static SHOPPING: HelpTopic = HelpTopic {
    id: "shopping",
    subtopics: &[HelpSubtopic {
        id: "basics",
        spoken: "Say 'add milk to the shopping list' and I'll put it on the family \
                 shopping list in WhatsApp.",
        phrasings: &[HelpPhrasing {
            phrase: "add milk to the shopping list",
            expected_tool: "add_to_shopping_list",
        }],
    }],
};

// ── Maths & conversions (owned by MathsSkill) ───────────────────────────

pub static MATHS: HelpTopic = HelpTopic {
    id: "maths",
    subtopics: &[HelpSubtopic {
        // Closed-loop finding (2026-07-26, this change): 'what is twelve
        // times eight' gets NO tool call from prod Gemma — only teach
        // phrasings shaped like the maths fragment's examples.
        id: "basics",
        spoken: "You can ask sums like 'what's twenty percent of eighty', or kitchen \
                 conversions like 'how many grams in an ounce'.",
        phrasings: &[
            HelpPhrasing {
                phrase: "what's twenty percent of eighty",
                expected_tool: "calculate",
            },
            HelpPhrasing {
                phrase: "how many grams in an ounce",
                expected_tool: "convert",
            },
        ],
    }],
};

// ── Lights (owned by ControlLightsSkill) ────────────────────────────────

pub static LIGHTS: HelpTopic = HelpTopic {
    id: "lights",
    subtopics: &[HelpSubtopic {
        id: "basics",
        spoken: "Say 'turn on the kitchen lights' or 'turn off the balcony lights'. You \
                 can also ask for a colour, like 'make the kitchen lights warm white'.",
        phrasings: &[
            HelpPhrasing {
                phrase: "turn on the kitchen lights",
                expected_tool: "control_lights_zone_set",
            },
            HelpPhrasing {
                phrase: "turn off the balcony lights",
                expected_tool: "control_lights_zone_set",
            },
        ],
    }],
};

/// The full authored topic set, mirroring the production registry the way
/// [`crate::skill_prompts::default_intent_tools`] mirrors the aggregator
/// union (lights included, like `control_lights_tools()` is). Order MUST
/// match `server.rs` skill registration order — bbc (music) registers
/// before timer — because the orchestrator's `HelpCatalog` assembles the
/// same set from registered skills and the enum order feeds the prompt
/// bytes; the assembly tests keep the two views honest.
pub fn default_topics() -> Vec<&'static HelpTopic> {
    vec![&MUSIC, &TIMERS, &SHOPPING, &WEATHER, &MATHS, &LIGHTS]
}

#[cfg(test)]
mod doc_shape_tests {
    use super::*;

    /// Spec: "Unknown or unmatched subtopic falls back to nearest subtopic"
    /// — every topic must carry the `basics` fallback answer.
    #[test]
    fn every_topic_has_a_basics_subtopic() {
        for topic in default_topics() {
            assert!(
                topic.subtopic("basics").is_some(),
                "topic '{}' has no 'basics' subtopic — the nearest-subtopic \
                 fallback needs one",
                topic.id
            );
        }
    }

    /// Spec: "Taught phrasings must parse" — a subtopic with no phrasings
    /// teaches nothing and silently escapes the closed-loop gate.
    #[test]
    fn every_subtopic_teaches_at_least_one_phrasing() {
        for topic in default_topics() {
            for sub in topic.subtopics {
                assert!(
                    !sub.phrasings.is_empty(),
                    "subtopic '{}/{}' has no taught phrasings",
                    topic.id,
                    sub.id
                );
            }
        }
    }

    /// Until `.scratch/timer-improvements/05` lands, "another timer" /
    /// "second timer" / "one more timer" phrasings parse to `extend_timer`
    /// or nothing (01 spike, bonus finding 2). The docs must neither teach
    /// them as phrasings nor speak them as suggestions.
    #[test]
    fn timer_docs_do_not_teach_forbidden_multi_timer_phrasings() {
        let forbidden = ["another timer", "second timer", "one more timer"];
        for sub in TIMERS.subtopics {
            for needle in forbidden {
                assert!(
                    !sub.spoken.to_lowercase().contains(needle),
                    "timers/{} speaks forbidden phrasing '{needle}'",
                    sub.id
                );
                for p in sub.phrasings {
                    assert!(
                        !p.phrase.to_lowercase().contains(needle),
                        "timers/{} teaches forbidden phrasing '{needle}'",
                        sub.id
                    );
                }
            }
        }
    }

    /// `.scratch/voice-help/04-no-route-teaching-backstop.md`: the no-route
    /// teaching backstop line is short, tool-name-free, invites the capability
    /// question, and is composed from the SAME category list the authored
    /// overview names — one source of truth for the spoken wording.
    // spec: voice-help/what-can-you-do-speaks-the-overview
    // spec: voice-help/the-no-route-teaching-backstop-reuses-the-authored-capability-categories
    // spec: speech-understanding/the-teaching-line-is-derived-from-the-authored-capability-overview
    #[test]
    fn no_route_teaching_is_short_and_derived_from_the_overview() {
        let line = no_route_teaching();
        assert!(
            line.split_whitespace().count() <= 30,
            "teaching backstop has grown past the 30-word budget: {line}"
        );
        // Tool identifiers must not leak into spoken text (same list as the
        // overview test).
        for tool in ["play_live_radio", "start_timer", "weather_query"] {
            assert!(!line.contains(tool), "teaching line leaks tool '{tool}'");
        }
        // Ends with the invitation to ask what it can do.
        assert!(
            line.trim_end().ends_with("Ask me what I can do."),
            "teaching line must end with the capability invitation: {line}"
        );
        // One source of truth: every category it names is also named by the
        // authored overview.
        for category in CATEGORIES {
            assert!(
                line.contains(category),
                "teaching line omits category '{category}'"
            );
            assert!(
                OVERVIEW.contains(category),
                "category '{category}' is not named by the authored OVERVIEW"
            );
        }
    }

    /// The overview names categories, never enumerates tool names, and ends
    /// with the teaching invitation.
    // spec: voice-help/what-can-you-do-speaks-the-overview
    #[test]
    fn overview_is_category_level_and_invites_a_topic_question() {
        assert!(OVERVIEW.contains("how do timers work"));
        // Tool identifiers must not leak into spoken text.
        for tool in ["play_live_radio", "start_timer", "weather_query"] {
            assert!(!OVERVIEW.contains(tool));
        }
        // ~15 s spoken ≈ well under 60 words.
        assert!(
            OVERVIEW.split_whitespace().count() <= 60,
            "overview has grown past the ~15 s budget"
        );
    }

    #[test]
    fn topic_ids_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for topic in default_topics() {
            assert!(seen.insert(topic.id), "duplicate topic id '{}'", topic.id);
        }
    }
}
