use std::{fs, path::PathBuf, sync::Arc};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use hexstrike::{App, config::Config, routes::router, tools};
use serde::Deserialize;
use tower::ServiceExt;

const START: &str = "<!-- parity:start -->";
const END: &str = "<!-- parity:end -->";

#[derive(Deserialize)]
struct Route {
    path: String,
    methods: Vec<String>,
    handler: String,
    line: usize,
}

fn probe_path(path: &str) -> String {
    path.replace("<int:pid>", "1").replace("<task_id>", "1")
}

async fn state(app: &Arc<App>, route: &Route) -> String {
    let method = route.methods[0].as_str();
    let body = if method == "GET" {
        Body::empty()
    } else {
        Body::from("{}")
    };
    let request = Request::builder()
        .method(method)
        .uri(probe_path(&route.path))
        .header("content-type", "application/json")
        .body(body)
        .unwrap();
    let response = router(app.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let error = value["error"].as_str().unwrap_or_default();
    match status {
        StatusCode::NOT_IMPLEMENTED => "501".into(),
        StatusCode::NOT_FOUND if error.starts_with("No route for") => "404: not routed".into(),
        StatusCode::FORBIDDEN if error.contains("Python execution") => "403: removed".into(),
        StatusCode::FORBIDDEN if error.contains("/api/command") => {
            "403: off without --allow-shell".into()
        }
        StatusCode::FORBIDDEN => "403".into(),
        _ => "ported".into(),
    }
}

#[tokio::test]
async fn migration_md_lists_every_python_route_with_its_state() {
    let routes: Vec<Route> = serde_json::from_str(tools::ROUTES_JSON).unwrap();
    assert_eq!(routes.len(), 156, "hexstrike_server.py route count changed");
    let dir: PathBuf =
        std::env::temp_dir().join(format!("hexstrike-parity-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let config = Config {
        files_dir: dir.clone(),
        search_path: Some(vec![dir.clone()]),
        ..Config::default()
    };
    let app = Arc::new(App::with_tools(config, tools::TOOLS_JSON));
    let mut table = String::from(
        "| Route | Methods | Handler | Python line | State |\n|---|---|---|---|---|\n",
    );
    let mut tally: Vec<(String, usize)> = Vec::new();
    for route in &routes {
        let state = state(&app, route).await;
        match tally.iter_mut().find(|(name, _)| *name == state) {
            Some((_, count)) => *count += 1,
            None => tally.push((state.clone(), 1)),
        }
        table.push_str(&format!(
            "| `{}` | {} | `{}` | {} | {} |\n",
            route.path,
            route.methods.join(", "),
            route.handler,
            route.line,
            state
        ));
    }
    let _ = fs::remove_dir_all(&dir);
    tally.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let summary = tally
        .iter()
        .map(|(state, count)| format!("{count} {state}"))
        .collect::<Vec<_>>()
        .join(", ");
    let section = format!(
        "{START}\n\n{routes} routes. {summary}.\n\n{table}\n{END}",
        routes = routes.len()
    );
    let doc = fs::read_to_string("MIGRATION.md").unwrap();
    let (before, rest) = doc
        .split_once(START)
        .expect("MIGRATION.md needs a parity section");
    let end = rest.find(END).expect("the parity section is not closed");
    let current = format!("{START}{}", &rest[..end + END.len()]);
    if std::env::var_os("HEXSTRIKE_WRITE_PARITY").is_some() {
        fs::write(
            "MIGRATION.md",
            format!("{before}{section}{}", &rest[end + END.len()..]),
        )
        .unwrap();
    } else {
        assert_eq!(
            current, section,
            "the parity table is out of date; regenerate it"
        );
    }
}
