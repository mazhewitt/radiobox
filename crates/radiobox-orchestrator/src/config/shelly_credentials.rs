//! Shelly Gen1 HTTP Basic credentials (`.scratch/shelly-basic-auth/01`).

/// Shelly Gen1 HTTP Basic login. `Debug` redacts the password so the
/// derived `Debug` on [`Config`] never leaks it into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct ShellyCredentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for ShellyCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellyCredentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// Reads `RADIOBOX_SHELLY_USERNAME` / `RADIOBOX_SHELLY_PASSWORD`. Both
/// set (non-empty) → credentials; neither → `None`; exactly one → `None`
/// plus a WARN naming the missing var.
pub(crate) fn shelly_credentials_from_env() -> Option<ShellyCredentials> {
    let read = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    match (
        read("RADIOBOX_SHELLY_USERNAME"),
        read("RADIOBOX_SHELLY_PASSWORD"),
    ) {
        (Some(username), Some(password)) => Some(ShellyCredentials { username, password }),
        (None, None) => None,
        (Some(_), None) => {
            tracing::warn!(
                "RADIOBOX_SHELLY_USERNAME set but RADIOBOX_SHELLY_PASSWORD missing — Shelly requests sent without auth"
            );
            None
        }
        (None, Some(_)) => {
            tracing::warn!(
                "RADIOBOX_SHELLY_PASSWORD set but RADIOBOX_SHELLY_USERNAME missing — Shelly requests sent without auth"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{shelly_credentials_from_env, ShellyCredentials};

    fn with_shelly_env(user: Option<&str>, pass: Option<&str>) -> Option<ShellyCredentials> {
        let _g = crate::config::tests::env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let keys = ["RADIOBOX_SHELLY_USERNAME", "RADIOBOX_SHELLY_PASSWORD"];
        let prev: Vec<_> = keys.iter().map(|k| std::env::var(k).ok()).collect();
        for (k, v) in keys.iter().zip([user, pass]) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        let out = shelly_credentials_from_env();
        for (k, v) in keys.iter().zip(prev) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        out
    }

    #[test]
    fn shelly_credentials_both_set() {
        assert_eq!(
            with_shelly_env(Some("admin"), Some("s3cret")),
            Some(ShellyCredentials {
                username: "admin".into(),
                password: "s3cret".into(),
            })
        );
    }

    #[test]
    fn shelly_credentials_neither_set_is_none() {
        assert_eq!(with_shelly_env(None, None), None);
    }

    #[test]
    fn shelly_credentials_only_one_set_is_none() {
        assert_eq!(with_shelly_env(Some("admin"), None), None);
        assert_eq!(with_shelly_env(None, Some("s3cret")), None);
    }

    #[test]
    fn shelly_credentials_debug_redacts_password() {
        let c = ShellyCredentials {
            username: "admin".into(),
            password: "s3cret".into(),
        };
        let dbg = format!("{c:?}");
        assert!(dbg.contains("admin"));
        assert!(!dbg.contains("s3cret"), "password leaked: {dbg}");
    }

    #[test]
    fn config_from_env_populates_shelly_credentials() {
        let _g = crate::config::tests::env_lock()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let keys = ["RADIOBOX_SHELLY_USERNAME", "RADIOBOX_SHELLY_PASSWORD"];
        let prev: Vec<_> = keys.iter().map(|k| std::env::var(k).ok()).collect();
        std::env::set_var("RADIOBOX_SHELLY_USERNAME", "admin");
        std::env::set_var("RADIOBOX_SHELLY_PASSWORD", "s3cret");
        std::env::set_var("RADIOBOX_ASR_URL", "http://127.0.0.1:8645");
        let cfg = crate::config::Config::from_env();
        for (k, v) in keys.iter().zip(prev) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        assert_eq!(
            cfg.expect("config from env").shelly_credentials,
            Some(ShellyCredentials {
                username: "admin".into(),
                password: "s3cret".into(),
            })
        );
    }
}
