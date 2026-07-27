//! Dump the exact prod aggregator prompt + tools to eval/prod_prompt.json.

use radiobox_common::skill_prompts::{default_intent_prompt, default_intent_tools};

fn main() {
    let out = serde_json::json!({
        "system_prompt": default_intent_prompt(),
        "tools": default_intent_tools(),
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
