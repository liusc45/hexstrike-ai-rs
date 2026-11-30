#[allow(dead_code)]
mod common;

use common::{capture_app, first_diff, fixtures, json_eq, outcome, strip};
use serde_json::Value;

#[tokio::test]
async fn answers_what_the_python_handler_answers() {
    let app = capture_app();
    for fixture in fixtures("bugbounty") {
        let rest = fixture.route.trim_start_matches("/api/bugbounty/");
        let body = fixture.body.clone().unwrap_or(Value::Null);
        let result = hexstrike::routes::bugbounty::handle(&app, rest, &fixture.query, &body).await;
        let (status, value) = outcome(result).await;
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
