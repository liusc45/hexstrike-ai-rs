pub mod render;
pub mod run;
pub mod spec;

use std::collections::HashMap;

pub use spec::Spec;

pub const TOOLS_JSON: &str = include_str!("../../tools/tools.json");
pub const ROUTES_JSON: &str = include_str!("../../tools/routes.json");

pub struct Registry {
    specs: HashMap<String, Spec>,
}

impl Registry {
    pub fn load(json: &str) -> Self {
        let specs: Vec<Spec> = serde_json::from_str(json)
            .unwrap_or_else(|error| panic!("invalid tools.json: {error}"));
        let specs = specs
            .into_iter()
            .map(|spec| (spec.route.clone(), spec))
            .collect();
        Self { specs }
    }

    pub fn get(&self, route: &str) -> Option<&Spec> {
        self.specs.get(route)
    }

    pub fn all(&self) -> impl Iterator<Item = &Spec> {
        self.specs.values()
    }

    pub fn counts(&self) -> (usize, usize) {
        let manual = self.specs.values().filter(|spec| spec.manual).count();
        (self.specs.len() - manual, manual)
    }
}
