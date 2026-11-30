use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{App, envelope::timestamp_now, error::ApiError, pyfmt::py_str};

type Reply = Result<(u16, Value), ApiError>;

pub async fn handle(
    _app: &App,
    rest: &str,
    _query: &str,
    body: &Value,
) -> Result<(u16, Value), ApiError> {
    match rest {
        "business-logic-workflow" => create_business_logic_workflow(body).await,
        "osint-workflow" => create_osint_workflow(body).await,
        "reconnaissance-workflow"
        | "vulnerability-hunting-workflow"
        | "file-upload-testing"
        | "comprehensive-assessment" => {
            Err(ApiError::not_implemented(&format!("/api/bugbounty/{rest}")))
        }
        _ => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            &format!("No route for /api/bugbounty/{rest}"),
        )),
    }
}

fn domain(body: &Value) -> Result<Option<&Value>, ApiError> {
    if body.is_null() {
        let mut error = ApiError::internal(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        );
        error.body = json!({"error": error.body["error"]});
        return Err(error);
    }
    Ok(body.get("domain"))
}

fn missing_domain() -> (u16, Value) {
    (400, json!({"error": "Domain is required"}))
}

fn success(workflow: Value) -> (u16, Value) {
    (
        200,
        json!({"success": true, "workflow": workflow, "timestamp": timestamp_now()}),
    )
}

async fn create_business_logic_workflow(body: &Value) -> Reply {
    let Some(domain) = domain(body)? else {
        return Ok(missing_domain());
    };
    Ok(success(json!({
        "target": domain,
        "business_logic_tests": [
            {"category": "Authentication Bypass", "tests": [
                {"name": "Password Reset Token Reuse", "method": "manual"},
                {"name": "JWT Algorithm Confusion", "method": "automated", "tool": "jwt_tool"},
                {"name": "Session Fixation", "method": "manual"},
                {"name": "OAuth Flow Manipulation", "method": "manual"}
            ]},
            {"category": "Authorization Flaws", "tests": [
                {"name": "Horizontal Privilege Escalation", "method": "automated", "tool": "arjun"},
                {"name": "Vertical Privilege Escalation", "method": "manual"},
                {"name": "Role-based Access Control Bypass", "method": "manual"}
            ]},
            {"category": "Business Process Manipulation", "tests": [
                {"name": "Race Conditions", "method": "automated", "tool": "race_the_web"},
                {"name": "Price Manipulation", "method": "manual"},
                {"name": "Quantity Limits Bypass", "method": "manual"},
                {"name": "Workflow State Manipulation", "method": "manual"}
            ]},
            {"category": "Input Validation Bypass", "tests": [
                {"name": "File Upload Restrictions", "method": "automated", "tool": "upload_scanner"},
                {"name": "Content-Type Bypass", "method": "manual"},
                {"name": "Size Limit Bypass", "method": "manual"}
            ]}
        ],
        "estimated_time": 480,
        "manual_testing_required": true
    })))
}

async fn create_osint_workflow(body: &Value) -> Reply {
    let Some(domain) = domain(body)? else {
        return Ok(missing_domain());
    };
    Ok(success(json!({
        "target": domain,
        "osint_phases": [
            {"name": "Domain Intelligence", "tools": [
                {"tool": "whois", "params": {"domain": domain}},
                {"tool": "dnsrecon", "params": {"domain": domain}},
                {"tool": "certificate_transparency", "params": {"domain": domain}}
            ]},
            {"name": "Social Media Intelligence", "tools": [
                {"tool": "sherlock", "params": {"username": "target_company"}},
                {"tool": "social_mapper", "params": {"company": domain}},
                {"tool": "linkedin_scraper", "params": {"company": domain}}
            ]},
            {"name": "Email Intelligence", "tools": [
                {"tool": "hunter_io", "params": {"domain": domain}},
                {"tool": "haveibeenpwned", "params": {"domain": domain}},
                {"tool": "email_validator", "params": {"domain": domain}}
            ]},
            {"name": "Technology Intelligence", "tools": [
                {"tool": "builtwith", "params": {"domain": domain}},
                {"tool": "wappalyzer", "params": {"domain": domain}},
                {"tool": "shodan", "params": {"query": format!("hostname:{}", py_str(domain))}}
            ]}
        ],
        "estimated_time": 240,
        "intelligence_types": ["technical", "social", "business", "infrastructure"]
    })))
}
