use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::Reply;
use crate::{envelope::timestamp_now, pyfmt::py_truthy};

struct Challenge {
    name: String,
    category: String,
    difficulty: String,
    points: i64,
    description: String,
    target: String,
}

impl Challenge {
    fn from_value(value: &Value) -> Self {
        let str_or = |key: &str, default: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or(default)
                .to_string()
        };
        Self {
            name: str_or("name", ""),
            category: str_or("category", "misc"),
            difficulty: str_or("difficulty", "unknown"),
            points: value.get("points").and_then(Value::as_i64).unwrap_or(100),
            description: str_or("description", ""),
            target: str_or("target", ""),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "category": self.category,
            "difficulty": self.difficulty,
            "points": self.points,
            "description": self.description,
            "target": self.target,
        })
    }
}

fn category_tools(category: &str) -> Vec<&'static str> {
    match category {
        "web" => vec!["httpx", "katana", "nuclei", "sqlmap", "gobuster", "arjun"],
        "crypto" => vec!["hashcat", "john", "hash-identifier", "rsatool", "factordb"],
        "pwn" => vec![
            "checksec",
            "ghidra",
            "radare2",
            "gdb-peda",
            "pwntools",
            "ropgadget",
        ],
        "forensics" => vec![
            "file", "binwalk", "exiftool", "steghide", "zsteg", "strings",
        ],
        "rev" => vec!["ghidra", "radare2", "gdb", "strings", "objdump"],
        "osint" => vec!["sherlock", "social-analyzer", "theharvester", "amass"],
        _ => vec!["file", "strings", "xxd", "binwalk"],
    }
}

fn category_strategies(category: &str) -> Vec<Value> {
    let entries: &[(&str, &str)] = match category {
        "web" => &[
            (
                "source_code_analysis",
                "Analyze HTML/JS source for hidden information",
            ),
            (
                "directory_traversal",
                "Test for path traversal vulnerabilities",
            ),
            ("sql_injection", "Test for SQL injection in all parameters"),
            (
                "xss_exploitation",
                "Test for XSS and exploit for admin access",
            ),
            ("authentication_bypass", "Test for auth bypass techniques"),
        ],
        "crypto" => &[
            (
                "frequency_analysis",
                "Perform frequency analysis for substitution ciphers",
            ),
            ("known_plaintext", "Use known plaintext attacks"),
            ("weak_keys", "Test for weak cryptographic keys"),
            (
                "mathematical_attacks",
                "Use mathematical properties to break crypto",
            ),
        ],
        "pwn" => &[
            ("buffer_overflow", "Exploit buffer overflow vulnerabilities"),
            ("format_string", "Exploit format string vulnerabilities"),
            ("rop_chains", "Build ROP chains for exploitation"),
            ("heap_exploitation", "Exploit heap-based vulnerabilities"),
        ],
        "forensics" => &[
            ("file_carving", "Recover deleted or hidden files"),
            (
                "metadata_analysis",
                "Analyze file metadata for hidden information",
            ),
            ("steganography", "Extract hidden data from images/audio"),
            ("memory_analysis", "Analyze memory dumps for artifacts"),
        ],
        "rev" => &[
            ("static_analysis", "Analyze binary without execution"),
            ("dynamic_analysis", "Analyze binary during execution"),
            ("unpacking", "Unpack packed/obfuscated binaries"),
            ("algorithm_recovery", "Reverse engineer algorithms"),
        ],
        _ => &[(
            "general_triage",
            "Inspect challenge artifacts and identify encoding or protocol",
        )],
    };
    entries
        .iter()
        .map(|(strategy, description)| json!({"strategy": strategy, "description": description}))
        .collect()
}

fn estimate_minutes(difficulty: &str, category: &str, description: &str) -> i64 {
    let base: f64 = match difficulty {
        "easy" => 30.0,
        "medium" => 60.0,
        "hard" => 120.0,
        "insane" => 240.0,
        _ => 90.0,
    };
    let mult: f64 = match category {
        "web" => 1.0,
        "crypto" => 1.3,
        "pwn" => 1.5,
        "forensics" => 1.2,
        "rev" => 1.4,
        "misc" => 0.8,
        "osint" => 0.9,
        _ => 1.0,
    };
    let complexity = (description.len() as f64 / 500.0).min(1.0);
    (base * mult * (1.0 + complexity * 0.3)).round() as i64
}

fn build_workflow(challenge: &Challenge) -> Value {
    let category = challenge.category.to_ascii_lowercase();
    let difficulty = challenge.difficulty.to_ascii_lowercase();
    let estimated_time = estimate_minutes(&difficulty, &category, &challenge.description);
    let success_probability = match difficulty.as_str() {
        "easy" => 0.85,
        "medium" => 0.65,
        "hard" => 0.45,
        "insane" => 0.25,
        _ => 0.5,
    };
    json!({
        "challenge": challenge.name,
        "category": challenge.category,
        "difficulty": challenge.difficulty,
        "points": challenge.points,
        "tools": category_tools(&category),
        "strategies": category_strategies(&category),
        "estimated_time": estimated_time,
        "success_probability": success_probability,
        "automation_level": "medium",
        "parallel_tasks": [],
        "dependencies": [],
        "fallback_strategies": ["manual_review", "collaborative_triage"],
        "resource_requirements": {"estimated_minutes": estimated_time},
        "expected_artifacts": [],
        "validation_steps": ["verify_flag_format"],
    })
}

pub(super) async fn create_challenge_workflow(body: &Value) -> Reply {
    if !py_truthy(&body["name"]) {
        return Ok((400, json!({"error": "Challenge name is required"})));
    }
    let challenge = Challenge::from_value(body);
    let workflow = build_workflow(&challenge);
    Ok((
        200,
        json!({
            "success": true,
            "workflow": workflow,
            "challenge": challenge.to_json(),
            "timestamp": timestamp_now(),
        }),
    ))
}

pub(super) async fn auto_solve_challenge(body: &Value) -> Reply {
    if !py_truthy(&body["name"]) {
        return Ok((400, json!({"error": "Challenge name is required"})));
    }
    let challenge = Challenge::from_value(body);
    let category = challenge.category.to_ascii_lowercase();
    let tools = category_tools(&category);
    let manual_steps: Vec<String> = category_strategies(&category)
        .into_iter()
        .filter_map(|item| item["description"].as_str().map(str::to_string))
        .collect();
    let estimated = estimate_minutes(
        &challenge.difficulty.to_ascii_lowercase(),
        &category,
        &challenge.description,
    );
    Ok((
        200,
        json!({
            "success": true,
            "solve_result": {
                "challenge_id": challenge.name,
                "status": "needs_manual_intervention",
                "automated_steps": [],
                "manual_steps": manual_steps,
                "confidence": 0.0,
                "estimated_completion": estimated,
                "artifacts": [],
                "flag_candidates": [],
                "next_actions": tools.iter().map(|t| format!("Run {t} against challenge artifacts")).collect::<Vec<_>>(),
            },
            "challenge": challenge.to_json(),
            "timestamp": timestamp_now(),
        }),
    ))
}

fn member_matches_category(skills: &[String], category: &str) -> bool {
    let has = |needle: &str| skills.iter().any(|s| s.eq_ignore_ascii_case(needle));
    match category {
        "web" => has("web") || has("webapp"),
        "crypto" => has("crypto") || has("cryptography"),
        "pwn" => has("pwn") || has("binary"),
        "forensics" => has("forensics") || has("investigation"),
        "rev" => has("reverse") || has("reversing") || has("rev"),
        "osint" => has("osint") || has("intelligence"),
        "misc" => true,
        _ => false,
    }
}

pub(super) async fn team_strategy(body: &Value) -> Reply {
    let challenges_val = &body["challenges"];
    if !py_truthy(challenges_val) {
        return Ok((400, json!({"error": "Challenges data is required"})));
    }
    let Some(items) = challenges_val.as_array() else {
        return Ok((
            400,
            json!({"error": "Challenges must be a list of objects"}),
        ));
    };
    let mut challenges = Vec::with_capacity(items.len());
    for item in items {
        if !item.is_object() {
            return Ok((400, json!({"error": "Each challenge must be an object"})));
        }
        challenges.push(Challenge::from_value(item));
    }
    let team_skills: HashMap<String, Vec<String>> = body
        .get("team_skills")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .map(|(member, val)| {
                    let skills = val
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    (member.clone(), skills)
                })
                .collect()
        })
        .unwrap_or_default();

    let mut assignments: Map<String, Value> = Map::new();
    let mut member_load: HashMap<String, usize> = HashMap::new();
    let mut priority_queue = Vec::new();
    let mut estimated_total_score = 0.0_f64;
    let mut time_allocation: Map<String, Value> = Map::new();
    for member in team_skills.keys() {
        assignments.insert(member.clone(), json!([]));
        member_load.insert(member.clone(), 0);
        time_allocation.insert(member.clone(), json!(0));
    }

    let mut members: Vec<&String> = team_skills.keys().collect();
    members.sort();

    for challenge in &challenges {
        let cat = challenge.category.to_ascii_lowercase();
        let diff = challenge.difficulty.to_ascii_lowercase();
        let difficulty_penalty = match diff.as_str() {
            "easy" => 1.0,
            "medium" => 0.9,
            "hard" => 0.7,
            "insane" => 0.5,
            _ => 0.8,
        };
        let mut best: Option<(&String, f64, i64)> = None;
        for member in &members {
            let skills = &team_skills[*member];
            let skill_mult = if member_matches_category(skills, &cat) {
                1.5
            } else {
                1.0
            };
            let score = challenge.points as f64 * skill_mult * difficulty_penalty;
            let est = estimate_minutes(&diff, &cat, &challenge.description);
            let load = *member_load.get(*member).unwrap_or(&0);
            let replace = match best {
                None => true,
                Some((prev_member, prev_score, _)) => {
                    score > prev_score
                        || ((score - prev_score).abs() < f64::EPSILON
                            && load < *member_load.get(prev_member).unwrap_or(&0))
                }
            };
            if replace {
                best = Some((member, score, est));
            }
        }
        if let Some((member, score, est)) = best {
            let entry = json!({
                "challenge": challenge.name,
                "category": challenge.category,
                "difficulty": challenge.difficulty,
                "points": challenge.points,
                "score": score,
                "estimated_time": est,
            });
            if let Some(list) = assignments.get_mut(member).and_then(Value::as_array_mut) {
                list.push(entry.clone());
            }
            *member_load.entry(member.clone()).or_insert(0) += 1;
            let prev_time = time_allocation[member].as_i64().unwrap_or(0);
            time_allocation.insert(member.clone(), json!(prev_time + est));
            estimated_total_score += score;
            priority_queue.push(json!({
                "member": member,
                "challenge": challenge.name,
                "score": score,
                "estimated_time": est,
            }));
        }
    }
    priority_queue.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["score"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok((
        200,
        json!({
            "success": true,
            "strategy": {
                "assignments": assignments,
                "priority_queue": priority_queue,
                "collaboration_opportunities": [],
                "resource_sharing": {},
                "estimated_total_score": estimated_total_score,
                "time_allocation": time_allocation,
            },
            "challenges_count": challenges.len(),
            "team_size": team_skills.len(),
            "timestamp": timestamp_now(),
        }),
    ))
}
