//! Each host's deploy targets its own WhatsApp group purely through the
//! per-host `radiobox_shopping_list_group_jid` host_var, rendered into
//! `RADIOBOX_SHOPPING_LIST_GROUP_JID`. This test reads the real Pi and dev-VM
//! host_vars, feeds each JID through `Config::from_env`, and checks that an
//! "add spaghetti" request posts to that host's group and no other. The
//! template rendering and the absence of hostname branches are covered by
//! `deploy/_lib/tests/test_shopping_list_write_per_host_group_jid.py`.

mod http_common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use std::path::Path;
use tower::util::ServiceExt;

fn host_var_jid(host: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy/ansible/inventory/host_vars")
        .join(format!("{host}.yml"));
    let text = std::fs::read_to_string(&path).expect("read host_vars");
    let line = text
        .lines()
        .find(|l| l.starts_with("radiobox_shopping_list_group_jid:"))
        .expect("host_vars sets radiobox_shopping_list_group_jid");
    line.split_once(':')
        .expect("key: value")
        .1
        .trim()
        .trim_matches('"')
        .to_string()
}

fn jid_from_env(jid: &str) -> String {
    let _guard = env_guard();
    let vars = [
        ("RADIOBOX_SHOPPING_LIST_GROUP_JID", jid),
        // from_env refuses to load without an ASR endpoint.
        ("RADIOBOX_ASR_URL", "http://127.0.0.1:1"),
    ];
    let previous: Vec<_> = vars
        .iter()
        .map(|(k, _)| (*k, std::env::var(k).ok()))
        .collect();
    for (k, v) in vars {
        std::env::set_var(k, v);
    }
    let loaded = Config::from_env();
    for (k, v) in previous {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
    loaded.expect("config from env").shopping_list_group_jid
}

async fn add_spaghetti_recipients(configured_jid: String) -> Vec<Value> {
    let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
    let cfg = config_with_bridge(&bridge.base_url, &configured_jid);
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/tools/add_to_shopping_list")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"item":"spaghetti","heard_text":"add spaghetti"}"#,
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let calls = calls.lock().expect("calls");
    calls.iter().map(|c| c["recipient"].clone()).collect()
}

// spec: shopping-list-write/pi-and-utm-target-distinct-groups-via-host-specific-config
#[tokio::test]
async fn pi_and_dev_vm_post_add_spaghetti_to_their_own_host_var_group() {
    let pi_jid = host_var_jid("radiobox-pi");
    let vm_jid = host_var_jid("radiobox-vm");
    assert!(pi_jid.ends_with("@g.us") && vm_jid.ends_with("@g.us"));
    assert_ne!(pi_jid, vm_jid, "the hosts must target distinct groups");

    let pi_recipients = add_spaghetti_recipients(jid_from_env(&pi_jid)).await;
    assert_eq!(pi_recipients, vec![Value::String(pi_jid.clone())]);

    let vm_recipients = add_spaghetti_recipients(jid_from_env(&vm_jid)).await;
    assert_eq!(vm_recipients, vec![Value::String(vm_jid.clone())]);
}
