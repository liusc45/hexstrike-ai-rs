#[allow(dead_code)]
mod common;

use common::{capture_app, first_diff, fixtures, json_eq, outcome, strip};
use serde_json::Value;

#[tokio::test]
async fn answers_what_the_python_handler_answers() {
    let app = capture_app();
    let mut replayed = 0;
    for fixture in fixtures("inspect") {
        let body = fixture.body.clone().unwrap_or(Value::Null);
        let route = fixture.route.rsplit('/').next().unwrap();
        let result = match route {
            "graphql_scanner" => hexstrike::routes::inspect::graphql_scanner(&app, &body).await,
            "jwt_analyzer" => hexstrike::routes::inspect::jwt_analyzer(&app, &body).await,
            "api_schema_analyzer" => {
                hexstrike::routes::inspect::api_schema_analyzer(&app, &body).await
            }
            other => panic!("{other} is not one of the three analyzers"),
        };
        let (status, value) = outcome(result).await;
        assert_eq!(status, fixture.status, "{}", fixture.name);
        let actual = strip(&value, &fixture.ignore);
        assert!(
            json_eq(&actual, &fixture.response),
            "{}: {}",
            fixture.name,
            first_diff(&actual, &fixture.response, "$")
        );
        replayed += 1;
    }
    assert_eq!(replayed, 18);
}
