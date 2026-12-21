#[allow(dead_code)]
mod common;

use common::{capture_app, first_diff, fixtures, json_eq, outcome, strip};
use serde_json::{Value, json};

const FIXED_ROUTES: &[&str] = &[
    "/api/ctf/create-challenge-workflow",
    "/api/ctf/auto-solve-challenge",
    "/api/ctf/team-strategy",
];

#[tokio::test]
async fn answers_what_the_python_handler_answers() {
    let app = capture_app();
    for fixture in fixtures("ctf") {
        // The three workflow routes previously replicated upstream CTFChallenge(target=...)
        // crashes (500); they now return 200 and are covered by dedicated tests below.
        if FIXED_ROUTES.contains(&fixture.route.as_str()) && fixture.status == 500 {
            continue;
        }
        let rest = fixture.route.trim_start_matches("/api/ctf/");
        let body = fixture.body.clone().unwrap_or(Value::Null);
        let result = hexstrike::routes::ctf::handle(&app, rest, &fixture.query, &body).await;
        let (status, value) = outcome(result).await;
        // team-strategy now validates non-array/non-object challenges as 400 instead of crashing.
        if fixture.route == "/api/ctf/team-strategy" && status == 400 && fixture.status == 500 {
            continue;
        }
        assert_eq!(status, fixture.status, "{} {}", fixture.name, fixture.route);
        let actual = strip(&value, &fixture.ignore);
        assert!(
            json_eq(&actual, &fixture.response),
            "{} {}: {}",
            fixture.name,
            fixture.route,
            first_diff(&actual, &fixture.response, "$")
        );
    }
}

#[tokio::test]
async fn ctf_workflow_routes_return_valid_200_responses() {
    let app = capture_app();
    let challenge = json!({
        "name": "baby-web",
        "category": "web",
        "difficulty": "easy",
        "points": 150,
        "description": "Find the hidden admin endpoint",
        "target": "http://127.0.0.1:8080"
    });

    let (status, workflow) =
        hexstrike::routes::ctf::handle(&app, "create-challenge-workflow", "", &challenge)
            .await
            .unwrap();
    assert_eq!(status, 200);
    assert_eq!(workflow["success"], true);
    assert_eq!(workflow["challenge"]["target"], "http://127.0.0.1:8080");
    assert_eq!(workflow["workflow"]["challenge"], "baby-web");
    assert!(!workflow["workflow"]["tools"].as_array().unwrap().is_empty());
    assert!(
        !workflow["workflow"]["strategies"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let (status, solve) =
        hexstrike::routes::ctf::handle(&app, "auto-solve-challenge", "", &challenge)
            .await
            .unwrap();
    assert_eq!(status, 200);
    assert_eq!(solve["success"], true);
    assert_eq!(solve["solve_result"]["challenge_id"], "baby-web");
    assert_eq!(solve["solve_result"]["status"], "needs_manual_intervention");
    assert!(
        !solve["solve_result"]["manual_steps"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let (status, strategy) = hexstrike::routes::ctf::handle(
        &app,
        "team-strategy",
        "",
        &json!({
            "challenges": [
                challenge,
                {"name": "rsa-1", "category": "crypto", "difficulty": "medium", "points": 200}
            ],
            "team_skills": {
                "alice": ["web"],
                "bob": ["crypto"]
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(strategy["success"], true);
    assert_eq!(strategy["challenges_count"], 2);
    assert_eq!(strategy["team_size"], 2);
    assert_eq!(
        strategy["strategy"]["assignments"]["alice"][0]["challenge"],
        "baby-web"
    );
    assert_eq!(
        strategy["strategy"]["assignments"]["bob"][0]["challenge"],
        "rsa-1"
    );
    assert!(
        strategy["strategy"]["estimated_total_score"]
            .as_f64()
            .unwrap()
            > 0.0
    );
}
