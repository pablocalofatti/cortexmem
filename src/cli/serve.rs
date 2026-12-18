use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;

use super::{db_path, load_config, open_server};
use crate::http::{
    HttpSecurity, is_loopback_host, load_or_create_token, start_http_server, token_path,
    validate_bind_host,
};

pub struct ServeOptions {
    pub host: String,
    pub port: u16,
    pub allow_remote: bool,
    pub cors_origins: Vec<String>,
    pub show_token: bool,
}

pub(crate) fn data_dir() -> PathBuf {
    db_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn merge_cors_origins(cli: &[String], config: &[String]) -> Vec<String> {
    let mut origins: Vec<String> = Vec::with_capacity(cli.len() + config.len());
    for origin in config.iter().chain(cli) {
        if !origins.contains(origin) {
            origins.push(origin.clone());
        }
    }
    origins
}

pub async fn run_serve(options: ServeOptions) -> Result<()> {
    validate_bind_host(&options.host, options.allow_remote)?;
    if !is_loopback_host(&options.host) {
        eprintln!(
            "warning: binding to non-loopback host '{}'; the API is reachable from the network over plain HTTP, so the bearer token and memories travel unencrypted unless a TLS reverse proxy sits in front",
            options.host
        );
    }

    let config = load_config()?;
    let origins = merge_cors_origins(&options.cors_origins, &config.http.cors_origins);
    let dir = data_dir();
    let token = load_or_create_token(&dir)?;
    let security = HttpSecurity::new(token.clone(), &origins)?;

    eprintln!("HTTP bearer token stored at {}", token_path(&dir).display());
    if options.show_token {
        println!("{}", token.as_str());
    }

    let server = Arc::new(open_server()?);
    start_http_server(server, security, &options.host, options.port).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_merge_cli_and_config_origins_without_duplicates() {
        let cli = vec!["http://a.test".to_string(), "http://b.test".to_string()];
        let config = vec!["http://b.test".to_string(), "http://c.test".to_string()];

        let merged = merge_cors_origins(&cli, &config);

        assert_eq!(
            merged,
            vec!["http://b.test", "http://c.test", "http://a.test"]
        );
    }

    #[test]
    fn should_return_empty_allowlist_when_nothing_configured() {
        let merged = merge_cors_origins(&[], &[]);

        assert!(merged.is_empty());
    }
}
