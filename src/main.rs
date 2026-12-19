mod api;
mod input;
mod markup;
mod schema;
mod storage;
mod web;

use std::{env, path::Path, sync::Arc};
use tokio::net::TcpListener;

struct Config {
    limit: usize,
    public_url: Option<String>,
    default_namespace: Option<String>,
    allowed_namespaces: Vec<String>,
}

impl Config {
    fn load() -> anyhow::Result<Self> {
        let max: usize = env::var("MAX_PASTE_MIB")
            .unwrap_or_else(|_| "32".into())
            .parse()?;
        anyhow::ensure!(max > 0 && max <= 1024, "invalid MAX_PASTE_MIB");
        let public_url = env::var("PUBLIC_URL").ok().filter(|s| !s.is_empty());
        let mut default_namespace = env::var("DEFAULT_NAMESPACE")
            .ok()
            .map(|s| s.to_ascii_lowercase());
        if let Some(base) = &public_url {
            let u = url::Url::parse(base)?;
            anyhow::ensure!(
                matches!(u.scheme(), "http" | "https")
                    && u.has_host()
                    && u.path() == "/"
                    && u.query().is_none()
                    && u.fragment().is_none()
                    && u.username().is_empty()
                    && u.password().is_none(),
                "invalid PUBLIC_URL"
            );
            default_namespace.get_or_insert_with(|| u.host_str().unwrap().to_string());
        }
        let allowed_namespaces: Vec<_> = env::var("NAMESPACES")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        if allowed_namespaces.is_empty() {
            default_namespace = None;
        }
        anyhow::ensure!(
            allowed_namespaces.is_empty() || default_namespace.is_some(),
            "set DEFAULT_NAMESPACE or PUBLIC_URL with NAMESPACES"
        );
        Ok(Self {
            limit: max * 1024 * 1024,
            public_url: public_url.map(|s| s.trim_end_matches('/').to_string()),
            default_namespace,
            allowed_namespaces,
        })
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pbpb=info".into()),
        )
        .init();
    let config = Config::load()?;
    let host = env::var("LISTEN_ADDRESS").unwrap_or_else(|_| "127.0.0.1".into());
    let port = env::var("LISTEN_PORT")
        .unwrap_or_else(|_| "10002".into())
        .parse::<u16>()?;
    let app = Arc::new(api::App {
        config,
        store: storage::Store::open(Path::new("data")).await?,
        conversions: tokio::sync::Semaphore::new(2),
    });
    let listener = TcpListener::bind((host.as_str(), port)).await?;
    tracing::info!(port, "server ready");
    let router = api::router(app.clone());
    tokio::select! {
        result = axum::serve(listener, router).with_graceful_shutdown(shutdown()) => result?,
        _ = app.store.worker() => anyhow::bail!("cleanup worker stopped"),
    }
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = term.recv() => (),
            _ = tokio::signal::ctrl_c() => (),
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
