//! Delivery to the Pi when one remote step fails: the error names the step,
//! the step returns Err, which `deliver_to_pi` and `main` propagate with `?`
//! (so the bootstrap exits non-zero), and the staged file
//! on the Pi is left in place for the operator to inspect.

use super::*;
use std::cell::RefCell;
use std::path::PathBuf;

/// Records every command and fails the one whose args contain `fail_on`.
struct FailingRunner {
    fail_on: &'static str,
    calls: RefCell<Vec<(String, Vec<String>)>>,
}

impl FailingRunner {
    fn new(fail_on: &'static str) -> Self {
        FailingRunner {
            fail_on,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn recorded(&self) -> Vec<(String, Vec<String>)> {
        self.calls.borrow().clone()
    }
}

impl CommandRunner for FailingRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<()> {
        self.calls.borrow_mut().push((
            program.to_string(),
            args.iter().map(|s| s.to_string()).collect(),
        ));
        if program == self.fail_on || args.contains(&self.fail_on) {
            bail!("{} exited non-zero (exit status: 1)", program);
        }
        Ok(())
    }
}

// spec: spotify-playback/bootstrap-with-pi-host-surfaces-a-clear-error-when-sudo-install-fails
#[test]
fn sudo_install_failure_names_the_step_and_leaves_the_staged_file_on_the_pi() {
    let runner = FailingRunner::new("install");

    let err = scp_to_pi_with_runner(&PathBuf::from("/tmp/spotify-token.json"), "mazhewitt@radiobox-pi", &runner)
        .expect_err("a failed sudo install must fail the bootstrap");

    let msg = format!("{:#}", err);
    assert!(
        msg.contains("sudo install step failed"),
        "diagnostic must name the sudo install step, got: {}",
        msg
    );
    assert!(
        !msg.contains("scp staging step failed"),
        "diagnostic must not blame scp, got: {}",
        msg
    );

    let calls = runner.recorded();
    assert_eq!(calls.len(), 2, "scp then install, no remote rm: {:?}", calls);
    assert_eq!(calls[0].0, "scp");
    assert_eq!(calls[1].1[1..3], ["sudo".to_string(), "install".to_string()]);
    assert!(
        !calls.iter().any(|(_, args)| args.contains(&"rm".to_string())),
        "the staged file on the Pi must be left in place: {:?}",
        calls
    );
}

// spec: spotify-playback/bootstrap-with-pi-host-surfaces-a-clear-error-when-sudo-install-fails
#[test]
fn scp_failure_names_the_scp_step_not_sudo_install() {
    let runner = FailingRunner::new("scp");

    let err = scp_to_pi_with_runner(&PathBuf::from("/tmp/spotify-token.json"), "mazhewitt@radiobox-pi", &runner)
        .expect_err("a failed scp must fail the bootstrap");

    let msg = format!("{:#}", err);
    assert!(
        msg.contains("scp staging step failed"),
        "diagnostic must name the scp step, got: {}",
        msg
    );
    assert!(
        !msg.contains("sudo install step failed"),
        "diagnostic must not blame sudo install, got: {}",
        msg
    );
    assert_eq!(runner.recorded().len(), 1, "nothing runs after a failed scp");
}

/// `deliver_to_pi_with_runner` stages the token at a path keyed on the process
/// id, which `tests::deliver_to_pi_leaves_no_local_token_copy` shares when the
/// tests run in parallel. Running the delivery in a child test process gives it
/// its own staging path.
const DELIVERY_CHILD_ENV: &str = "RADIOBOX_SPOTIFY_AUTH_DELIVERY_CHILD";

// spec: spotify-playback/bootstrap-with-pi-host-surfaces-a-clear-error-when-sudo-install-fails
#[test]
fn sudo_install_failure_fails_the_delivery_main_propagates() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sudo_install_failure_tests::delivery_with_failing_sudo_install_child",
            "--ignored",
            "--test-threads=1",
        ])
        .env(DELIVERY_CHILD_ENV, "1")
        .output()
        .expect("spawning the child test process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "delivery child test must run and pass:\n{}\n{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "run as a child process by sudo_install_failure_fails_the_delivery_main_propagates"]
fn delivery_with_failing_sudo_install_child() {
    if std::env::var_os(DELIVERY_CHILD_ENV).is_none() {
        return;
    }
    let runner = FailingRunner::new("install");
    let tok = PersistedToken {
        refresh_token: "RT".to_string(),
        client_id: "cid".to_string(),
        obtained_at: 0,
        scopes: SCOPES.to_string(),
    };

    // `main` calls `deliver_to_pi(..)?`, so an Err here is a non-zero exit.
    let err = deliver_to_pi_with_runner(&tok, "mazhewitt@radiobox-pi", &runner)
        .expect_err("a failed sudo install must fail delivery, so the bootstrap exits non-zero");

    let msg = format!("{:#}", err);
    assert!(
        msg.contains("sudo install step failed"),
        "diagnostic must name the sudo install step, got: {}",
        msg
    );
    let calls = runner.recorded();
    assert_eq!(calls.len(), 2, "scp then install, no remote rm: {:?}", calls);
}
