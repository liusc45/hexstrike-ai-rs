use std::{cmp::Ordering, collections::HashMap};

use serde_json::{Map, Value};

use super::spec::{Cond, Op, Part, Parts, Spec};
use crate::pyfmt::{py_eq, py_str, py_truthy};

#[derive(Debug)]
pub struct EvalError(pub String);

pub type Eval<T> = Result<T, EvalError>;

type Response = (u16, Value);

#[derive(Debug)]
pub struct Rendered {
    pub command: String,
    pub recovery: bool,
    pub cache: bool,
    pub timeout: Option<f64>,
    pub mkdirs: Vec<String>,
}

pub enum Outcome {
    Respond(Response),
    Run(Rendered, Interp),
}

#[derive(Default)]
pub struct Interp {
    params: Map<String, Value>,
    builders: HashMap<String, String>,
    mkdirs: Vec<String>,
    sets: Vec<(String, Value)>,
}

pub fn evaluate(spec: &Spec, body: &Value) -> Eval<Outcome> {
    let mut params = Map::new();
    for (name, meta) in &spec.params {
        let value = match body.get(name) {
            Some(value) => value.clone(),
            None if meta.has_default => meta.default.clone(),
            None => return Err(EvalError(format!("'{name}'"))),
        };
        params.insert(name.clone(), value);
    }
    let mut interp = Interp {
        params,
        ..Interp::default()
    };
    if let Some(response) = interp.run(&spec.pre)? {
        return Ok(Outcome::Respond(response));
    }
    let exec = spec
        .exec
        .as_ref()
        .ok_or_else(|| EvalError("route has no exec".into()))?;
    let recovery = match &exec.recovery_cond {
        Some(cond) => interp.test(cond)?,
        None => exec.kind == "recovery",
    };
    let cache = exec.cache.is_empty() || py_truthy(&interp.value(&exec.cache)?);
    let timeout = match &exec.timeout {
        Some(parts) => match interp.value(parts)? {
            Value::Number(number) => number.as_f64(),
            _ => None,
        },
        None => None,
    };
    let command = interp.builders.get(&exec.cmd).cloned().unwrap_or_default();
    let mkdirs = std::mem::take(&mut interp.mkdirs);
    Ok(Outcome::Run(
        Rendered {
            command,
            recovery,
            cache,
            timeout,
            mkdirs,
        },
        interp,
    ))
}

impl Interp {
    pub fn post(&mut self, ops: &[Op], mut envelope: Value) -> Eval<Result<Value, Response>> {
        if let Some(response) = self.run(ops)? {
            return Ok(Err(response));
        }
        if let Value::Object(map) = &mut envelope {
            for (key, value) in std::mem::take(&mut self.sets) {
                map.insert(key, value);
            }
        }
        Ok(Ok(envelope))
    }

    fn run(&mut self, ops: &[Op]) -> Eval<Option<Response>> {
        for op in ops {
            match op {
                Op::Bset { target, text } => {
                    let value = self.value(text)?;
                    self.builders.insert(target.clone(), py_str(&value));
                }
                Op::Badd { target, text } => {
                    let value = self.value(text)?;
                    let builder = self
                        .builders
                        .get_mut(target)
                        .ok_or_else(|| EvalError(format!("'{target}' is not defined")))?;
                    builder.push_str(&py_str(&value));
                }
                Op::Mkdir { path } => {
                    let value = self.value(path)?;
                    if value.is_null() {
                        return Err(EvalError("mkdir on None".into()));
                    }
                    self.mkdirs.push(py_str(&value));
                }
                Op::ResultSet { key, value } => self.sets.push((key.clone(), self.value(value)?)),
                Op::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    let branch = if self.test(cond)? { then } else { otherwise };
                    if let Some(response) = self.run(branch)? {
                        return Ok(Some(response));
                    }
                }
                Op::Respond { status, body } => {
                    let mut json = Map::new();
                    for (key, parts) in body {
                        json.insert(key.clone(), self.value(parts)?);
                    }
                    return Ok(Some((*status, Value::Object(json))));
                }
            }
        }
        Ok(None)
    }

    fn value(&self, parts: &Parts) -> Eval<Value> {
        if parts.len() == 1 {
            return self.part(&parts[0]);
        }
        let mut text = String::new();
        for part in parts {
            text.push_str(&py_str(&self.part(part)?));
        }
        Ok(Value::String(text))
    }

    fn part(&self, part: &Part) -> Eval<Value> {
        match part {
            Part::Text(text) => Ok(Value::String(text.clone())),
            Part::Lit(value) => Ok(value.clone()),
            Part::Var { name, replace } => {
                let raw = match self.params.get(name) {
                    Some(value) => value.clone(),
                    None => Value::String(
                        self.builders
                            .get(name)
                            .cloned()
                            .ok_or_else(|| EvalError(format!("'{name}' is not defined")))?,
                    ),
                };
                if replace.is_empty() {
                    return Ok(raw);
                }
                if raw.is_null() {
                    return Err(EvalError("replace on None".into()));
                }
                let mut text = py_str(&raw);
                for (from, to) in replace {
                    text = text.replace(from.as_str(), to.as_str());
                }
                Ok(Value::String(text))
            }
        }
    }

    fn test(&self, cond: &Cond) -> Eval<bool> {
        Ok(match cond {
            Cond::Truthy(parts) => py_truthy(&self.value(parts)?),
            Cond::Not(inner) => !self.test(inner)?,
            Cond::And(list) => {
                let mut all = true;
                for cond in list {
                    if !self.test(cond)? {
                        all = false;
                        break;
                    }
                }
                all
            }
            Cond::Or(list) => {
                let mut any = false;
                for cond in list {
                    if self.test(cond)? {
                        any = true;
                        break;
                    }
                }
                any
            }
            Cond::Eq(pair) => py_eq(&self.value(&pair.0)?, &self.value(&pair.1)?),
            Cond::Ne(pair) => !py_eq(&self.value(&pair.0)?, &self.value(&pair.1)?),
            Cond::In(pair) => py_in(&self.value(&pair.0)?, &self.value(&pair.1)?)?,
            Cond::NotIn(pair) => !py_in(&self.value(&pair.0)?, &self.value(&pair.1)?)?,
            Cond::Is(pair) => py_is(&self.value(&pair.0)?, &self.value(&pair.1)?),
            Cond::IsNot(pair) => !py_is(&self.value(&pair.0)?, &self.value(&pair.1)?),
            Cond::Gt(pair) => self.compare(pair)? == Ordering::Greater,
            Cond::Ge(pair) => self.compare(pair)? != Ordering::Less,
            Cond::Lt(pair) => self.compare(pair)? == Ordering::Less,
            Cond::Le(pair) => self.compare(pair)? != Ordering::Greater,
        })
    }

    fn compare(&self, pair: &(Parts, Parts)) -> Eval<Ordering> {
        let left = self.value(&pair.0)?;
        let right = self.value(&pair.1)?;
        let number = |value: &Value| match value {
            Value::Number(number) => number.as_f64(),
            Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
            _ => None,
        };
        if let (Some(left), Some(right)) = (number(&left), number(&right)) {
            return Ok(left.partial_cmp(&right).unwrap_or(Ordering::Equal));
        }
        if let (Value::String(left), Value::String(right)) = (&left, &right) {
            return Ok(left.cmp(right));
        }
        Err(EvalError(
            "ordering not supported between these values".into(),
        ))
    }
}

fn py_in(needle: &Value, haystack: &Value) -> Eval<bool> {
    match haystack {
        Value::String(text) => match needle {
            Value::String(part) => Ok(text.contains(part.as_str())),
            _ => Err(EvalError("in <string> requires a string".into())),
        },
        Value::Array(items) => Ok(items.iter().any(|item| py_eq(item, needle))),
        Value::Object(map) => Ok(needle.as_str().is_some_and(|key| map.contains_key(key))),
        _ => Err(EvalError("argument is not iterable".into())),
    }
}

fn py_is(left: &Value, right: &Value) -> bool {
    matches!(
        (left, right),
        (Value::Null, Value::Null)
            | (Value::Bool(true), Value::Bool(true))
            | (Value::Bool(false), Value::Bool(false))
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn evaluate_json(spec: &str, body: Value) -> Eval<Outcome> {
        evaluate(
            &serde_json::from_str(spec).unwrap_or_else(|error| panic!("{error}: {spec}")),
            &body,
        )
    }

    const NMAP: &str = r#"{"route":"nmap","method":"POST","tool":"nmap","manual":false,"manual_reason":"","shell":false,
        "params":{"target":{"default":"","has_default":true},"scan_type":{"default":"-sCV","has_default":true},
                  "ports":{"default":"","has_default":true},"additional_args":{"default":"-T4 -Pn","has_default":true}},
        "pre":[{"op":"if","cond":{"not":{"truthy":[{"var":"target"}]}},"then":[{"op":"respond","status":400,"body":{"error":["Target parameter is required"]}}],"else":[]},
               {"op":"bset","target":"command","text":["nmap ",{"var":"scan_type"}]},
               {"op":"if","cond":{"truthy":[{"var":"ports"}]},"then":[{"op":"badd","target":"command","text":[" -p ",{"var":"ports"}]}],"else":[]},
               {"op":"if","cond":{"truthy":[{"var":"additional_args"}]},"then":[{"op":"badd","target":"command","text":[" ",{"var":"additional_args"}]}],"else":[]},
               {"op":"badd","target":"command","text":[" ",{"var":"target"}]}],
        "exec":{"op":"exec","kind":"recovery","tool":"nmap","cache":[{"lit":true}],"cmd":"command"},
        "post":[]}"#;

    #[test]
    fn renders_like_the_python_handler() {
        let Outcome::Run(rendered, _) = evaluate_json(NMAP, json!({"target": "scanme"})).unwrap()
        else {
            panic!()
        };
        assert_eq!(rendered.command, "nmap -sCV -T4 -Pn scanme");
        assert!(rendered.recovery && rendered.cache);
        let Outcome::Run(rendered, _) = evaluate_json(
            NMAP,
            json!({"target": "h", "scan_type": "-sV", "ports": "80,443", "additional_args": ""}),
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(rendered.command, "nmap -sV -p 80,443 h");
    }

    #[test]
    fn explicit_null_is_not_the_default_and_validation_responds() {
        let Outcome::Run(rendered, _) =
            evaluate_json(NMAP, json!({"target": "h", "ports": null})).unwrap()
        else {
            panic!()
        };
        assert_eq!(rendered.command, "nmap -sCV -T4 -Pn h");
        let Outcome::Respond((status, body)) = evaluate_json(NMAP, json!({})).unwrap() else {
            panic!()
        };
        assert_eq!(
            (status, body),
            (400, json!({"error": "Target parameter is required"}))
        );
    }

    #[test]
    fn missing_required_key_is_a_server_error_like_python() {
        let spec = r#"{"route":"x","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":false,
            "params":{"url":{"default":null,"has_default":false}},"pre":[],"exec":null,"post":[]}"#;
        assert!(evaluate_json(spec, json!({})).is_err());
    }

    #[test]
    fn python_semantics_for_truthiness_equality_and_membership() {
        let cond = |cond: &str, body: Value| {
            let spec = format!(
                r#"{{"route":"x","method":"POST","tool":null,"manual":false,"manual_reason":"","shell":false,"params":{{"a":{{"default":null,"has_default":true}},"b":{{"default":null,"has_default":true}}}},"pre":[{{"op":"if","cond":{cond},"then":[{{"op":"respond","status":418,"body":{{"error":["hit"]}}}}],"else":[]}}],"exec":{{"op":"exec","kind":"plain","tool":null,"cache":[],"cmd":"x"}},"post":[]}}"#
            );
            matches!(
                evaluate_json(&spec, body).unwrap_or_else(|error| panic!("{cond}: {error:?}")),
                Outcome::Respond((418, _))
            )
        };
        assert!(cond(
            r#"{"eq":[[{"var":"a"}],[{"lit":true}]]}"#,
            json!({"a": 1})
        ));
        assert!(!cond(
            r#"{"eq":[[{"var":"a"}],[{"lit":"1"}]]}"#,
            json!({"a": 1})
        ));
        assert!(cond(
            r#"{"not_in":[[{"var":"a"}],[{"lit":["dir","dns"]}]]}"#,
            json!({"a": "x"})
        ));
        assert!(cond(
            r#"{"in":[[{"var":"a"}],[{"lit":"abc"}]]}"#,
            json!({"a": "b"})
        ));
        assert!(cond(
            r#"{"and":[{"truthy":[{"var":"a"}]},{"truthy":[{"var":"b"}]}]}"#,
            json!({"a": [0], "b": 1})
        ));
        assert!(cond(r#"{"truthy":[{"var":"b"}]}"#, json!({"b": "false"})));
    }
}
