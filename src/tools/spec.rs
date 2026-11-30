use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug)]
pub enum Part {
    Text(String),
    Var {
        name: String,
        replace: Vec<(String, String)>,
    },
    Lit(Value),
}

pub type Parts = Vec<Part>;

impl<'de> Deserialize<'de> for Part {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Text(String),
            Var {
                #[serde(rename = "var")]
                name: String,
                #[serde(default)]
                replace: Vec<(String, String)>,
            },
            Lit {
                #[serde(rename = "lit")]
                value: Value,
            },
        }

        Ok(match Raw::deserialize(deserializer)? {
            Raw::Text(text) => Part::Text(text),
            Raw::Var { name, replace } => Part::Var { name, replace },
            Raw::Lit { value } => Part::Lit(value),
        })
    }
}

pub type Pair = (Parts, Parts);

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cond {
    Truthy(Parts),
    Not(Box<Cond>),
    And(Vec<Cond>),
    Or(Vec<Cond>),
    Eq(Pair),
    Ne(Pair),
    In(Pair),
    NotIn(Pair),
    Is(Pair),
    IsNot(Pair),
    Gt(Pair),
    Ge(Pair),
    Lt(Pair),
    Le(Pair),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Bset {
        target: String,
        text: Parts,
    },
    Badd {
        target: String,
        text: Parts,
    },
    Mkdir {
        path: Parts,
    },
    ResultSet {
        key: String,
        value: Parts,
    },
    If {
        cond: Cond,
        then: Vec<Op>,
        #[serde(rename = "else", default)]
        otherwise: Vec<Op>,
    },
    Respond {
        status: u16,
        body: BTreeMap<String, Parts>,
    },
}

#[derive(Clone, Debug, Deserialize)]
pub struct Exec {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub cache: Parts,
    #[serde(default = "default_command")]
    pub cmd: String,
    #[serde(default)]
    pub recovery_cond: Option<Cond>,
    #[serde(default)]
    pub timeout: Option<Parts>,
}

fn default_command() -> String {
    "command".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct Param {
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub has_default: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Spec {
    pub route: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub manual_reason: String,
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub params: BTreeMap<String, Param>,
    #[serde(default)]
    pub pre: Vec<Op>,
    #[serde(default)]
    pub exec: Option<Exec>,
    #[serde(default)]
    pub post: Vec<Op>,
}
