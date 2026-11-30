#![forbid(unsafe_code)]

use std::{io::Write, sync::Arc, time::Duration};

use hexstrike::{App, VERSION, config, routes};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match config::parse(&args) {
        Ok(config::Command::Mcp) => {
            eprintln!(
                "hexstrike: 'mcp' is not part of this port yet; run 'hexstrike serve' and keep using hexstrike_mcp.py against it (see MIGRATION.md)"
            );
            std::process::exit(2);
        }
        Ok(config::Command::Serve(config)) => serve(config).await,
        Err(error) => {
            eprintln!("hexstrike: {error}");
            std::process::exit(2);
        }
    }
}

async fn serve(config: config::Config) {
    let app = Arc::new(App::new(config));
    let (auto, manual) = app.tools.counts();
    let listener = tokio::net::TcpListener::bind((app.config.host.as_str(), app.config.port))
        .await
        .unwrap_or_else(|error| {
            eprintln!(
                "hexstrike: cannot bind {}:{}: {error}",
                app.config.host, app.config.port
            );
            std::process::exit(1);
        });
    let address = listener
        .local_addr()
        .expect("bound listener has a local address");
    eprintln!(
        "hexstrike {VERSION} listening on http://{address} (tool routes: {auto} automatic, {manual} pending; /api/command: {})",
        if app.config.allow_shell {
            "enabled"
        } else {
            "disabled"
        },
    );
    let _ = std::io::stderr().flush();

    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("install SIGTERM handler");
    let triggered = Arc::new(tokio::sync::Notify::new());
    let shutdown = {
        let triggered = triggered.clone();
        async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = terminate.recv() => {},
            }
            triggered.notify_one();
        }
    };
    let deadline = async {
        triggered.notified().await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    };

    tokio::select! {
        result = axum::serve(listener, routes::router(app)).with_graceful_shutdown(shutdown) => {
            if let Err(error) = result {
                eprintln!("hexstrike: {error}");
                std::process::exit(1);
            }
        }
        _ = deadline => eprintln!("hexstrike: shutdown deadline reached, running tools were terminated"),
    }
}
