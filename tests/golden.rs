use std::collections::HashMap;

use axum::http::StatusCode;
use hexstrike::{
    tokenize::{Tokenized, tokenize},
    tools::{
        Spec, TOOLS_JSON,
        render::{Outcome, evaluate},
    },
};
use serde_json::{Map, Value, json};

const ENVELOPE: [&str; 8] = [
    "stdout",
    "stderr",
    "return_code",
    "success",
    "timed_out",
    "partial_results",
    "execution_time",
    "timestamp",
];

fn golden() -> Vec<Value> {
    serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tools/golden.json"))
            .unwrap(),
    )
    .unwrap()
}

fn specs() -> HashMap<String, Spec> {
    let specs: Vec<Spec> = serde_json::from_str(TOOLS_JSON).unwrap();
    specs
        .into_iter()
        .map(|spec| (spec.route.clone(), spec))
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn extra(value: &Value) -> Value {
    let map: Map<String, Value> = value
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, _)| !ENVELOPE.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Value::Object(map)
}

fn awkward(params: &Value) -> bool {
    params
        .as_object()
        .is_some_and(|map| map.values().any(|value| value == &json!("a b\"c'd\\e")))
}

#[test]
fn golden_vectors_render_identically() {
    let by_route = specs();
    let mut checked = 0usize;
    let mut server_errors = 0usize;
    for case in golden() {
        let route = case["route"].as_str().unwrap();
        let spec = &by_route[route];
        let params = &case["params"];
        let expected = case["status"].as_u64().unwrap() as u16;
        match evaluate(spec, params) {
            Ok(Outcome::Respond((status, body))) => {
                assert_eq!(status, expected, "{route} {params}");
                if expected != StatusCode::INTERNAL_SERVER_ERROR.as_u16() {
                    assert_eq!(body, case["body"], "{route} {params}");
                }
            }
            Ok(Outcome::Run(rendered, mut interp)) => {
                assert_eq!(expected, StatusCode::OK.as_u16(), "{route} {params}");
                assert_eq!(
                    rendered.command,
                    case["command"].as_str().unwrap(),
                    "{route} {params}"
                );
                assert_eq!(
                    rendered.recovery,
                    case["kind"] == "recovery",
                    "{route} {params}"
                );
                assert_eq!(
                    rendered.cache,
                    case["cache"].as_bool().unwrap(),
                    "{route} {params}"
                );
                assert_eq!(
                    rendered.mkdirs,
                    strings(&case["mkdirs"]),
                    "{route} {params}"
                );
                assert_eq!(
                    rendered.timeout,
                    case["timeout"].as_f64(),
                    "{route} {params}"
                );
                let envelope = json!({
                    "stdout": "", "stderr": "", "return_code": 0, "success": true, "timed_out": false,
                    "partial_results": false, "execution_time": 0.0, "timestamp": "T",
                });
                let out = interp.post(&spec.post, envelope).unwrap().unwrap();
                assert_eq!(extra(&out), case["extra"], "{route} {params}");
            }
            Err(error) => {
                assert_eq!(
                    expected,
                    StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
                    "{route} {params}: {error:?}"
                );
                server_errors += 1;
            }
        }
        checked += 1;
    }
    assert!(checked >= 1844, "every golden vector is replayed");
    eprintln!(
        "golden vectors replayed: {checked} (server-error cases compared by status only: {server_errors})"
    );
}

#[test]
fn only_templates_with_shell_syntax_reach_a_shell() {
    let golden = golden();
    for spec in specs().into_values().filter(|spec| !spec.manual) {
        let mut shell_commands = 0usize;
        for case in golden.iter().filter(|case| {
            case["route"] == spec.route && case["status"] == 200 && !awkward(&case["params"])
        }) {
            let command = case["command"].as_str().unwrap();
            let shell = matches!(tokenize(command), Ok(Tokenized::NeedsShell(_)));
            assert!(
                !shell || spec.shell,
                "{} tokenizes as shell syntax but is not flagged: {command}",
                spec.route
            );
            shell_commands += usize::from(shell);
        }
        assert_eq!(
            shell_commands > 0,
            spec.shell,
            "{} shell flag does not match its templates",
            spec.route
        );
    }
}
