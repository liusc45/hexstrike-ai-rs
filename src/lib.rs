#![deny(unsafe_code)]

pub mod cache;
pub mod capped;
pub mod config;
pub mod envelope;
pub mod error;
pub mod executor;
pub mod files;
pub mod health;
#[allow(unsafe_code)]
mod pgid;
pub mod process;
pub mod pyfmt;
pub mod routes;
pub mod telemetry;
pub mod tokenize;
pub mod tools;
pub mod util;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(3600);
const CACHE_SIZE: usize = 1000;
const CACHE_TTL: Duration = Duration::from_secs(3600);

pub struct App {
    pub config: config::Config,
    pub cache: cache::Cache,
    pub telemetry: telemetry::Telemetry,
    pub processes: process::Registry,
    pub tools: tools::Registry,
    pub files: files::Files,
    pub pool: routes::proc::Pool,
    pub recovery: routes::errors::Recovery,
    pub start: Instant,
}

pub type Shared = Arc<App>;

impl App {
    pub fn new(config: config::Config) -> Self {
        Self::with_tools(config, tools::TOOLS_JSON)
    }

    pub fn with_tools(config: config::Config, specs: &str) -> Self {
        let cache = cache::Cache::new(CACHE_SIZE, CACHE_TTL);
        let files = files::Files::new(config.files_dir.clone());
        Self {
            cache,
            files,
            pool: routes::proc::Pool::default(),
            recovery: routes::errors::Recovery::default(),
            telemetry: telemetry::Telemetry::default(),
            processes: process::Registry::default(),
            tools: tools::Registry::load(specs),
            start: Instant::now(),
            config,
        }
    }
}
