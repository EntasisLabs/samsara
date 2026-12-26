use anyhow::Result;
use stasis::prelude::StasisRuntime;

pub(super) async fn open() -> Result<StasisRuntime> {
    let Some(path) = std::env::var_os("SAMSARA_SURREAL_CONFIG") else {
        return Ok(StasisRuntime::sqlite_file("jobs.db").await?);
    };
    #[cfg(not(feature = "surreal-ws"))]
    {
        let _ = path;
        anyhow::bail!("SAMSARA_SURREAL_CONFIG requires a build with --features surreal-ws")
    }
    #[cfg(feature = "surreal-ws")]
    remote::connect(std::path::Path::new(&path)).await
}

#[cfg(feature = "surreal-ws")]
mod remote {
    use super::*;
    use anyhow::{Context, ensure};
    use serde::Deserialize;
    use stasis::sdk_prelude::SurrealAuth;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        endpoint: String,
        namespace: String,
        database: String,
        auth: Option<Auth>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Auth {
        username: String,
        password: String,
    }

    fn parse(bytes: &[u8]) -> Result<Config> {
        let config: Config = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!("invalid Samsara SurrealDB config"))?;
        let address = config
            .endpoint
            .strip_prefix("ws://")
            .context("expected ws://host:port")?;
        ensure!(
            !address.is_empty()
                && !address.contains(['@', '/', '?', '#', '\\'])
                && !address.contains(char::is_whitespace),
            "expected ws://host:port without credentials or path"
        );
        ensure!(
            !config.namespace.trim().is_empty() && !config.database.trim().is_empty(),
            "namespace and database are required"
        );
        if let Some(auth) = &config.auth {
            ensure!(
                !auth.username.trim().is_empty() && !auth.password.is_empty(),
                "incomplete SurrealDB credentials"
            );
        }
        Ok(config)
    }

    pub(super) async fn connect(path: &std::path::Path) -> Result<StasisRuntime> {
        ensure!(
            path.is_absolute(),
            "SAMSARA_SURREAL_CONFIG must be an absolute path"
        );
        let config = parse(&std::fs::read(path).context("reading Samsara SurrealDB config")?)?;
        let auth = config
            .auth
            .map(|a| SurrealAuth::new(a.username, a.password));
        StasisRuntime::surreal_ws_with_auth(
            config.endpoint,
            config.namespace,
            config.database,
            auth,
        )
        .await
        .context("opening Samsara SurrealDB store")
    }

    #[test]
    fn validates_remote_settings() {
        let mut value = serde_json::json!({"endpoint":"ws://localhost:8000","namespace":"ci","database":"test"});
        let check = |v: &serde_json::Value| parse(v.to_string().as_bytes());
        assert!(check(&value).unwrap().auth.is_none());
        value["auth"] = serde_json::json!({"username":"test"});
        assert!(check(&value).is_err());
        value["auth"]["password"] = "secret".into();
        assert!(check(&value).unwrap().auth.is_some());
        for invalid in [
            "mem://",
            "http://host",
            "ws://",
            "ws://user:secret@host",
            "ws://host?secret",
        ] {
            value["endpoint"] = invalid.into();
            assert!(check(&value).is_err());
        }
    }
}
