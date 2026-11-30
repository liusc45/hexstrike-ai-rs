use super::*;

#[test]
fn validation_errors_match_python() {
    for (key, message) in [
        ("endpoint", "GraphQL endpoint parameter is required"),
        ("jwt_token", "JWT token parameter is required"),
        ("schema_url", "Schema URL parameter is required"),
    ] {
        assert_eq!(
            required(&json!({}), key, message).unwrap_err(),
            json!({"error": message})
        );
        for falsy in [
            json!(""),
            json!(null),
            json!(false),
            json!(0),
            json!([]),
            json!({}),
        ] {
            assert!(required(&json!({key: falsy}), key, message).is_err());
        }
        assert_eq!(
            required(&json!({key: "x"}), key, message).unwrap(),
            json!("x")
        );
    }
}

#[test]
fn base64_round_trip_and_known_vectors() {
    assert_eq!(b64_encode(b""), "");
    assert_eq!(b64_encode(b"Hello"), "SGVsbG8=");
    assert_eq!(
        b64_encode(br#"{"alg":"none","typ":"JWT"}"#),
        "eyJhbGciOiJub25lIiwidHlwIjoiSldUIn0="
    );
    for data in [
        b"".as_slice(),
        b"f".as_slice(),
        b"fo".as_slice(),
        b"foo".as_slice(),
        b"foob".as_slice(),
        b"fooba".as_slice(),
        b"foobar".as_slice(),
        [0u8, 255, 128, 62, 63].as_slice(),
    ] {
        assert_eq!(b64_decode(&b64_encode(data)).unwrap(), data);
    }
    assert_eq!(b64_decode("SGVsbG8=").unwrap(), b"Hello");
    assert_eq!(b64_decode("SGVsbG8").unwrap(), b"Hello");
    assert_eq!(b64_decode("SGVsbG8====").unwrap(), b"Hello");
    assert!(b64_decode("A").is_err());
}

#[test]
fn jwt_token_info_for_known_token() {
    let header = b64_encode(br#"{"alg":"HS256","typ":"JWT"}"#)
        .trim_end_matches('=')
        .to_string();
    let payload = b64_encode(br#"{"sub":"1234567890","name":"John Doe","iat":1516239022}"#)
        .trim_end_matches('=')
        .to_string();
    let token = format!("{header}.{payload}.sig");
    let mut results = json!({"vulnerabilities": [], "token_info": {}, "attack_vectors": []});
    jwt_inspect(&token, &mut results);
    assert_eq!(
        results["token_info"]["header"],
        json!({"alg": "HS256", "typ": "JWT"})
    );
    assert_eq!(results["token_info"]["payload"]["name"], json!("John Doe"));
    assert_eq!(results["token_info"]["algorithm"], json!("HS256"));
    assert_eq!(results["attack_vectors"], json!(["hmac_key_confusion"]));
    assert_eq!(
        results["vulnerabilities"][0]["type"],
        json!("hmac_algorithm")
    );
    assert_eq!(
        results["vulnerabilities"][1]["type"],
        json!("no_expiration")
    );
    assert_eq!(results["vulnerabilities"].as_array().unwrap().len(), 2);
}

#[test]
fn jwt_none_algorithm_and_expiration() {
    let header = b64_encode(br#"{"alg":"none","typ":"JWT"}"#)
        .trim_end_matches('=')
        .to_string();
    let payload = b64_encode(br#"{"exp":9999999999}"#)
        .trim_end_matches('=')
        .to_string();
    let mut results = json!({"vulnerabilities": [], "token_info": {}, "attack_vectors": []});
    jwt_inspect(&format!("{header}.{payload}."), &mut results);
    assert_eq!(
        results["vulnerabilities"],
        json!([{"type": "none_algorithm", "severity": "CRITICAL", "description": "JWT uses 'none' algorithm - no signature verification"}])
    );
    assert!(results["attack_vectors"].as_array().unwrap().is_empty());
}

#[test]
fn jwt_malformed_token_keeps_token_info_empty() {
    let mut results = json!({"vulnerabilities": [], "token_info": {}, "attack_vectors": []});
    jwt_inspect("abc.def", &mut results);
    assert_eq!(
        results["vulnerabilities"][0]["type"],
        json!("malformed_token")
    );
    assert_eq!(results["token_info"], json!({}));
}

#[test]
fn query_depth_string_matches_python() {
    assert_eq!(deep_query(0), "field");
    assert_eq!(deep_query(1), "{ field }");
    assert_eq!(
        deep_query(10),
        "{ { { { { { { { { { field } } } } } } } } } }"
    );
    assert_eq!(repeat_count(&json!(10)).unwrap(), 10);
    assert_eq!(repeat_count(&json!(true)).unwrap(), 1);
    assert_eq!(repeat_count(&json!(false)).unwrap(), 0);
    assert_eq!(repeat_count(&json!(-3)).unwrap(), 0);
    assert_eq!(repeat_count(&json!(10.5)).unwrap_err(), "float");
    assert_eq!(repeat_count(&json!("10")).unwrap_err(), "str");
    assert_eq!(repeat_count(&json!(null)).unwrap_err(), "NoneType");
}

#[test]
fn batch_query_string_matches_python() {
    let expected = format!("[{}]", [r#"{"query":"{field}"}"#].repeat(10).join(","));
    assert_eq!(batch_query(), expected);
}

#[test]
fn introspection_query_cleaning_matches_python() {
    let tokens = [
        "{",
        "__schema {",
        "types {",
        "name",
        "fields {",
        "name",
        "type {",
        "name",
        "}",
        "}",
        "}",
        "}",
        "}",
    ];
    let gaps = [9, 11, 13, 13, 15, 15, 17, 15, 13, 11, 9, 7];
    let mut expected = String::new();
    for (i, token) in tokens.iter().enumerate() {
        expected.push_str(token);
        if let Some(gap) = gaps.get(i) {
            expected.push_str(&" ".repeat(*gap));
        }
    }
    assert_eq!(clean_introspection_query(), expected);
}

#[test]
fn token_truncation_matches_python() {
    assert_eq!(truncate_token("short"), "short");
    assert_eq!(truncate_token(&"b".repeat(50)), "b".repeat(50));
    assert_eq!(
        truncate_token(&"a".repeat(51)),
        format!("{}...", "a".repeat(50))
    );
}

#[test]
fn schema_analysis_issues_and_recommendations() {
    let content =
        r#"{"paths":{"/login":{"post":{"summary":"Login","parameters":[{"name":"Password"}]}}}}"#;
    let mut analysis = json!({"endpoints_found": [], "security_issues": [], "recommendations": []});
    schema_analyze(&json!("openapi"), content, &mut analysis).unwrap();
    assert_eq!(analysis["endpoints_found"].as_array().unwrap().len(), 1);
    assert_eq!(analysis["endpoints_found"][0]["method"], json!("POST"));
    let issues = analysis["security_issues"].as_array().unwrap();
    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0]["issue"], json!("no_authentication"));
    assert_eq!(issues[1]["issue"], json!("sensitive_parameter"));
    assert_eq!(
        issues[1]["description"],
        json!("Sensitive parameter detected: password")
    );
    assert_eq!(analysis["recommendations"].as_array().unwrap().len(), 6);
    let mut bad = json!({"security_issues": [], "recommendations": []});
    schema_analyze(&json!("openapi"), "not json", &mut bad).unwrap();
    assert_eq!(bad["security_issues"][0]["issue"], json!("invalid_json"));
    assert_eq!(bad["recommendations"], json!([]));
}
