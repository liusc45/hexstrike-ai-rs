use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use hexstrike::{App, config::Config, routes::router};
use serde_json::Value;
use tower::util::ServiceExt;

pub const TEST_TOOLS: &str = r#"[
 {"route":"fake","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,
  "params":{"target":{"default":"","has_default":true},"use_recovery":{"default":true,"has_default":true}},
  "pre":[{"op":"if","cond":{"not":{"truthy":[{"var":"target"}]}},"then":[{"op":"respond","status":400,"body":{"error":["Target parameter is required"]}}],"else":[]},
         {"op":"bset","target":"command","text":["hexstrike-fake ",{"var":"target"}]}],
  "exec":{"op":"exec","kind":"recovery","tool":"fake","cache":[{"lit":true}],"cmd":"command","recovery_cond":{"truthy":[{"var":"use_recovery"}]}},
  "post":[]},
 {"route":"wrapped","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,
  "params":{"target":{"default":"","has_default":true}},
  "pre":[{"op":"bset","target":"command","text":["timeout 3 hexstrike-fake echo ",{"var":"target"}]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"slow","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,"params":{},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-fake --sleep"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[{"lit":true}],"cmd":"command","timeout":[{"lit":1}]},"post":[]},
 {"route":"detached","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,"params":{},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-fake --detach"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"missing","method":"POST","tool":"hexstrike-missing","manual":false,"manual_reason":"","shell":false,"params":{},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-missing --version"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[{"lit":true}],"cmd":"command"},"post":[]},
 {"route":"recovered","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,
  "params":{"target":{"default":"","has_default":true}},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-fake ",{"var":"target"}]}],
  "exec":{"op":"exec","kind":"recovery","tool":"recovered","cache":[],"cmd":"command"},"post":[]},
 {"route":"piped","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":true,"params":{},
  "pre":[{"op":"bset","target":"command","text":["printf 'piped\\n' | hexstrike-fake"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"piped-strict","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":false,"params":{},
  "pre":[{"op":"bset","target":"command","text":["printf 'piped\\n' | hexstrike-fake"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"broken","method":"POST","tool":"hexstrike-broken","manual":false,"manual_reason":"","shell":false,"params":{},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-broken"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"mkdirs","method":"POST","tool":"hexstrike-fake","manual":false,"manual_reason":"","shell":false,
  "params":{"dir":{"default":"","has_default":true}},
  "pre":[{"op":"mkdir","path":[{"var":"dir"}]},{"op":"bset","target":"command","text":["hexstrike-fake ok"]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"strict","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":false,
  "params":{"url":{"default":null,"has_default":false}},
  "pre":[{"op":"bset","target":"command","text":["hexstrike-fake ",{"var":"url"}]}],
  "exec":{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"command"},"post":[]},
 {"route":"legacy","method":"POST","tool":null,"manual":true,"manual_reason":"writes a temp script","shell":false}
]"#;

const FAKE: &str = "#!/bin/sh\necho \"argc=$#\"\nfor a in \"$@\"; do echo \"arg=$a\"; done\n[ \"$1\" = --sleep ] && sleep 30\n[ \"$1\" = --detach ] && { sleep 5 & exit 0; }\n[ \"$1\" = --fail ] && { echo boom >&2; exit 1; }\nexit 0\n";
const WRAPPER: &str = "#!/bin/sh\ndir=$(dirname \"$0\")\nshift\nexec \"$dir/$@\"\n";
static SEQUENCE: AtomicUsize = AtomicUsize::new(0);

fn install(name: &str, script: &[u8]) -> PathBuf {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use std::os::unix::fs::PermissionsExt;
    let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let dir = std::env::temp_dir().join("hexstrike-rs-test-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let staged = dir.join(format!("{name}.{}", std::process::id()));
    std::fs::write(&staged, script).unwrap();
    let mut permissions = std::fs::metadata(&staged).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&staged, permissions).unwrap();
    std::fs::rename(&staged, dir.join(name)).unwrap();
    dir
}

fn fake_bin() -> PathBuf {
    let dir = install("hexstrike-fake", FAKE.as_bytes());
    install("timeout", WRAPPER.as_bytes());
    install(
        "hexstrike-broken",
        b"#!/nonexistent/hexstrike-interpreter\n",
    );
    dir
}

pub fn test_app_with(tools: &str) -> Arc<App> {
    let files_dir = std::env::temp_dir().join(format!(
        "hexstrike-rs-test-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&files_dir).unwrap();
    let config = Config {
        files_dir,
        allow_shell: true,
        search_path: Some(vec![
            fake_bin(),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ]),
        ..Config::default()
    };
    Arc::new(App::with_tools(config, tools))
}

pub fn test_app() -> Arc<App> {
    test_app_with(TEST_TOOLS)
}

pub async fn call(
    app: Arc<App>,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(
            body.map_or_else(String::new, |value| value.to_string()),
        ))
        .unwrap();
    serve(app, request).await
}

#[allow(dead_code)]
pub async fn call_raw(
    app: Arc<App>,
    method: &str,
    uri: &str,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    serve(app, request).await
}

async fn serve(app: Arc<App>, request: Request<Body>) -> (StatusCode, Value) {
    let response = router(app).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 200 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[derive(serde::Deserialize)]
#[allow(dead_code)]
pub struct Fixture {
    pub name: String,
    pub method: String,
    pub route: String,
    #[serde(default)]
    pub query: String,
    pub body: Option<Value>,
    pub status: u16,
    pub response: Value,
    #[serde(default)]
    pub ignore: Vec<String>,
}

#[allow(dead_code)]
pub fn fixtures(family: &str) -> Vec<Fixture> {
    let path = format!(
        "{}/tests/fixtures/{family}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
}

#[allow(dead_code)]
pub async fn outcome(result: Result<(u16, Value), hexstrike::error::ApiError>) -> (u16, Value) {
    match result {
        Ok(ok) => ok,
        Err(error) => (error.status.as_u16(), error.body),
    }
}

#[allow(dead_code)]
pub fn strip(value: &Value, ignore: &[String]) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| {
                    key.as_str() != "execution_time"
                        && key.as_str() != "timestamp"
                        && !ignore.contains(key)
                })
                .map(|(key, item)| (key.clone(), strip(item, ignore)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| strip(item, ignore)).collect()),
        other => other.clone(),
    }
}

#[allow(dead_code)]
pub fn json_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
            _ => a == b,
        },
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, item)| b.get(key).is_some_and(|other| json_eq(item, other)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| json_eq(x, y))
        }
        _ => left == right,
    }
}

#[allow(dead_code)]
pub fn first_diff(left: &Value, right: &Value, path: &str) -> String {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            if let Some(key) = a.keys().find(|key| !b.contains_key(*key)) {
                return format!("{path}.{key}: rust has it, python does not");
            }
            if let Some(key) = b.keys().find(|key| !a.contains_key(*key)) {
                return format!("{path}.{key}: python has it, rust does not");
            }
            for (key, item) in a {
                if !json_eq(item, &b[key]) {
                    return first_diff(item, &b[key], &format!("{path}.{key}"));
                }
            }
            format!("{path}: equal")
        }
        (Value::Array(a), Value::Array(b)) if a.len() != b.len() => {
            format!(
                "{path}: rust has {a_len} items, python has {b_len}",
                a_len = a.len(),
                b_len = b.len()
            )
        }
        (Value::Array(a), Value::Array(b)) => a
            .iter()
            .zip(b)
            .enumerate()
            .find(|(_, (x, y))| !json_eq(x, y))
            .map_or(format!("{path}: equal"), |(index, (x, y))| {
                first_diff(x, y, &format!("{path}[{index}]"))
            }),
        _ => format!("{path}: rust={left} python={right}"),
    }
}

#[allow(dead_code)]
pub fn capture_app() -> Arc<App> {
    let manifest: Value = serde_json::from_str(include_str!("../../tools/stubs.json")).unwrap();
    let stamp = format!(
        "{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let stubs = std::env::temp_dir().join(format!("hexstrike-stubs-{stamp}"));
    std::fs::create_dir_all(&stubs).unwrap();
    let stub = "#!/bin/sh\nif [ \"$(basename \"$0\")\" = timeout ]; then shift; exec \"$@\"; fi\nprintf \"ARG:%s\\n\" \"$@\"\n";
    for name in manifest["echo"].as_array().unwrap() {
        let path = stubs.join(name.as_str().unwrap());
        std::fs::write(&path, stub).unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
    }
    for name in manifest["real"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        let real = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
            .iter()
            .map(|base| PathBuf::from(format!("{base}/{name}")))
            .find(|path| path.exists())
            .unwrap_or_else(|| panic!("the capture harness needs /usr/bin/{name}"));
        std::os::unix::fs::symlink(real, stubs.join(name)).unwrap();
    }
    let files_dir = std::env::temp_dir().join(format!("hexstrike-files-{stamp}"));
    std::fs::create_dir_all(&files_dir).unwrap();
    let config = Config {
        files_dir,
        search_path: Some(vec![stubs]),
        ..Config::default()
    };
    Arc::new(App::new(config))
}
