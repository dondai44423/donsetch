//! Runtime configuration: one typed struct, layered sources, one home.
//!
//! Layers, lowest to highest precedence:
//!   1. serde defaults (this file, matching the historical runtime defaults)
//!   2. legacy env names (the pre-v4 scattered knobs, exact trigger semantics preserved)
//!   3. `donsetch.toml` file layer (`DONSETCH_CONFIG` explicit, or the default location)
//!   4. new env names: `DONSETCH_<SECTION>__<KEY>` (two underscores = one dot)
//!
//! Standard process vars (HTTP_PROXY, SSL_CERT_FILE, TZ, LANG, NO_COLOR,
//! PLAYWRIGHT_BROWSERS_PATH, PATH, HOME, ...) stay ambient and are read at
//! call time; the config value of the mirrored knob wins over the ambient
//! var whenever it is set.
//!
//! Notes:
//! - `DONSETCH_CACHE_DIR` is NOT a knob: `paths::cache_dir()` keeps reading
//!   it per call so tests can isolate state; `paths.cache_dir` in the TOML
//!   layer is the fallback when the env var is absent.
//! - `DONSETCH_NO_CONFIG_FILE=1` skips the file layer entirely (hermetic
//!   runs, CI).
//! - Values from the new env layer or TOML fail the whole load when
//!   unparsable or out of range (loud, with the key path named). Legacy
//!   names keep their historical silent-fallback semantics, except that a
//!   bad value now also emits a stderr warning.
//! - `cargo test` users are broken by design: the global is frozen at first
//!   use. Our runner is nextest (one process per test), which makes the env
//!   layers behave exactly like before for every test.

use config::Source as _;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// The struct
// ---------------------------------------------------------------------------

macro_rules! section {
    ($name:ident { $($(#[$field_attr:meta])* $field:ident : $ty:ty = $default:expr),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            $($(#[$field_attr])* pub $field: $ty,)*
        }
        impl Default for $name {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }
    };
}

section!(TransportSection {
    kind: TransportKind = TransportKind::Stdio,
    host: String = "127.0.0.1".into(),
    port: u16 = 8765,
    token: String = String::new(),
    timeout_secs: u64 = 300,
    cors: bool = false,
});

section!(McpSection {
    text_only: bool = true,
    url_handles: bool = true,
});

section!(PathsSection {
    cache_dir: String = String::new(),
});

section!(StateSection {
    no_disk_state: bool = false,
    route_memory: RouteMemory = RouteMemory::ReadWrite,
});

section!(ProxySection {
    from_environment: bool = true,
    /// Trust the selected proxy to resolve names and reject private destinations.
    remote_dns: bool = false,
    http: String = String::new(),
    https: String = String::new(),
    all: String = String::new(),
    no_proxy: String = String::new(),
    pool: Vec<String> = Vec::new(),
    egress_persist: bool = true,
    /// Opt-in (default false): web_fetch rides proxy-pool lanes,
    /// sticky per host, rotating on 429/407/dead/timeout. Off skips
    /// the pool and keeps configured forward proxies.
    fetch_rotate: bool = false,
    /// Crawl uses the pool by default. Off keeps configured forward proxies.
    crawl_rotate: bool = true,
});

section!(TlsSection {
    cert_file: String = String::new(),
    cert_dir: String = String::new(),
    mldsa_sigalgs: bool = true,
});

section!(PersonaSection {
    timezone: String = String::new(),
    locale: String = String::new(),
});

section!(CliSection {
    color: ColorMode = ColorMode::Auto,
});

section!(FetchSection {
    allow_private_egress: bool = false,
    h3: bool = false,
    alt_svc: bool = true,
    shadow_fetch: ShadowFetch = ShadowFetch::Auto,
    shadow_deadline_ms: u64 = 3000,
    adapters: bool = true,
    adapter_dump_dir: String = String::new(),
    crawl_shape: bool = true,
    prewarm: bool = true,
    pdf_max_mb: usize = 100,
    pdf_max_pages: usize = 500,
    ocr: bool = true,
    ocr_max_pages: u32 = 25,
    /// Intra-op threads per ONNX OCR session (0 = auto, capped at 4).
    /// Bounding this avoids spawning 2x-core thread pools in long-lived MCP
    /// daemons (#475).
    ocr_threads: u32 = 0,
    /// Idle seconds before cached OCR ONNX sessions are dropped to release
    /// CPU memory arenas and worker threads (0 = keep loaded for process life,
    /// default 120s, #475).
    ocr_idle_secs: u64 = 120,
    resume_ttl_secs: u64 = 7200,
    host_pace_file: bool = true,
    /// How long a resolved name is reused in-process, in seconds. The
    /// host resolver is a network round trip on a box without a local
    /// caching daemon, and one fetch asks for the same name twice (the
    /// SSRF guard, then the connect). 0 disables the cache.
    dns_cache_ttl_secs: u64 = 30,
});

section!(BypassSection {
    enabled: bool = true,
    zone: String = String::new(),
    max_daily: u32 = 50,
    timeout_secs: u64 = 120,
    render: bool = false,
    endpoint: String = String::new(),
    cache: bool = true,
    cache_ttl_secs: u64 = 21_600,
    cache_max_entries: u32 = 200,
});

section!(SearchSection {
    /// Include Parallel's anonymous keyless MCP search source for searches without
    /// a language override. Set false to disable.
    parallel_mcp: bool = true,
    /// Include Keenable's keyless public search endpoint for searches without
    /// a language override. Set false to disable.
    keenable: bool = true,
    /// Include Exa's keyless public MCP search endpoint for searches without
    /// a language override. Set false to disable.
    exa_mcp: bool = true,
    /// Base URL of a self-hosted SearXNG or SearXNG-compatible (e.g. Degoog)
    /// instance (`http(s)://host:port`, optional subpath or default query
    /// params). Queries `/search?format=json` directly without spawning a
    /// plugin executable (#476).
    searxng_url: String = String::new(),
    /// Legacy mobile-protocol probe setting; default search uses native CSE.
    google_profile: String = String::new(),
    /// Deprecated no-op, kept so a config file that carries it still loads:
    /// search has no cross-encoder (5.3.0 §8). Removed in 6.0.
    rerank_topup: bool = true,
    /// Deprecated no-op: search runs no ONNX session and has no threads to set.
    /// Removed in 6.0.
    rerank_threads: u32 = 0,
    brightdata_zone: String = String::new(),
    /// Deprecated no-op: ranking no longer applies host-quality priors.
    /// Accepted for configuration compatibility; removed in 6.0.
    quality_prior: bool = true,
    /// B4: agent-outcome feedback (must_contain miss / content_ok=false).
    /// DEFAULT OFF until the 24h soak proves it. Never triggers
    /// extra fetches; only soft-demotes (class, host) for ranking.
    outcome_feedback: bool = false,
    /// D5: the most lanes one search may ask. A lane past the budget is
    /// reported `not-asked`, never silently dropped.
    request_budget: usize = 6,
    /// Search fan-out hard timeout in milliseconds (1000..=120000, default
    /// 4000). Soft/late marks, per-lane budgets, and engine connect timeouts
    /// scale coherently from this value for high-RTT or proxied links (#470).
    timeout_ms: u64 = 4000,
    /// Run search lanes one at a time instead of in parallel waves, giving
    /// every planned engine a turn with no early stop (for slow links, #478).
    sequential: bool = false,
    /// Number of general search engines launched in the initial wave (1..=8,
    /// default 3; `sequential = true` runs strictly one lane at a time, #478).
    wave_size: usize = 3,
    /// How much of the top family vote the lexical evidence may move a result
    /// by, 0..=1. **0 ships**: a hand-set share was measured against the vote and
    /// lost (`entity` −0.12, `paper` −0.12 hit@1 over 86 rows), because BM25
    /// rewards a page for repeating the query and the vote carries what three
    /// indexes already learned. The evidence reaches the ranking through the
    /// trained model instead, whose weights are fitted on the bench and gated on
    /// held-out rows; this window applies wherever the model does not rank.
    tie_window: f64 = 0.0,
    /// Rank with the compiled-in linear model (`search/rank_weights.rs`) on the
    /// query shapes it was shipped for. Off ranks by the fusion alone: the switch that measures
    /// one against the other on the same candidates (`search-bench --replay`).
    learned_rank: bool = true,
    /// C4: cancel stragglers once ≥2 distinct ranking families agree
    /// on a top-3 URL. Kill: DONSETCH_NO_SEARCH_EARLY.
    search_early: bool = true,
    /// C2: compile site:/filetype:/intitle: per-engine (strip from
    /// engines that ignore them). Kill: DONSETCH_NO_QUERY_COMPILE.
    query_compile: bool = true,
    /// C5: extract byte-derived featured/instant/knowledge answers from SERP
    /// HTML. Default OFF: the block is page content, and search's place is the
    /// URL plus a short snippet — the fetch tool reads the page. A SERP's
    /// "featured snippet" also arrives with the wrapper URL attached.
    /// Kill: DONSETCH_NO_SERP_INSTANT.
    serp_instant: bool = false,
    /// Deprecated no-op, kept so an old config or environment still loads:
    /// search carries no model, no ONNX and no cross-encoder (5.3.0 §8). The
    /// ranking is BM25+ over the answer set, RM3 and a linear model with
    /// compiled-in weights. Setting it warns once and changes nothing.
    /// Removed in 6.0.
    rerank: bool = false,
    /// Fetch the top results to replace SERP snippets with the pages' own
    /// title and description, and park the bodies for the next fetch.
    /// OFF by default: it is one page fetch per result (five per search), which
    /// is an agent's traffic to spend only when it asks. Default off since 5.2.
    enrich: bool = false,
});

section!(BrowserSection {
    chromium_path: String = String::new(),
    /// External Chromium DevTools Protocol endpoint (`http(s)://host:port` or
    /// `ws(s)://...`) for `web_screenshot` on hosts without local Chrome (e.g. NAS/containers).
    cdp_url: String = String::new(),
    playwright_path: String = String::new(),
    route_probes: bool = true,
    probe_scan_secs: u64 = 120,
    probe_stale_secs: u64 = 21_600,
    login_force: bool = false,
    /// Tier 2. `auto`: when the local engine reads only a wall or a shell, one
    /// owned Bladebro browser renders the page, and the render is judged by the
    /// same extractor, wall detector and content contract as any other answer.
    /// `off`: the local engine is the whole system (and no browser is ever
    /// launched for a fetch). `donsetch browser off` writes this.
    tier: BrowserTier = BrowserTier::Auto,
    /// Bladebro browsers kept for tier 2 (1..=4). One browser serves one page
    /// at a time, so a parallel batch queues behind the pool instead of
    /// stomping one tab.
    lanes: usize = 2,
    /// Idle seconds before a lane's browser shuts down; the next escalation
    /// pays a cold restart (~3 s) instead of holding ~0.7 GB of Chromium.
    /// The warm lane answers in milliseconds, so this is the memory/latency dial.
    idle_secs: u64 = 300,
    /// Never start a browser with less than this left on the caller's deadline:
    /// a render that cannot finish is a wall reported late, not a rescue.
    deadline_floor_ms: u64 = 3000,
    /// How long a rendered page is served before the next read asks again, in
    /// seconds. The host's own observed change rate refines it in learned state;
    /// this is the starting value (0 = always revalidate).
    render_ttl_secs: u64 = 900,
    /// Harvest a render's evidence for the local engine (`auto`: clearance
    /// cookies and mined request contracts, each kept only after a tier-1 read
    /// proves it), or `off`.
    harvest: HarvestMode = HarvestMode::Auto,
    /// Seed a new lane's browser profile from the machine's seasoned Bladebro
    /// profile (`auto`) so the first render is not a virgin browser that every
    /// vendor challenges; `fresh` starts an empty profile that seasons itself.
    seed: SeedMode = SeedMode::Auto,
    /// The `bladebro` binary. Empty finds it on `PATH` (and the usual install
    /// locations); a path here wins.
    bladebro_path: String = String::new(),
});

/// Tier-2 policy: whether an owned browser may render a page the local engine
/// could not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BrowserTier {
    #[default]
    Auto,
    Off,
}

/// Whether a render's evidence is harvested for later local reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HarvestMode {
    #[default]
    Auto,
    Off,
}

/// Where a lane's browser profile starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SeedMode {
    #[default]
    Auto,
    Fresh,
}

section!(DebugSection {
    ghost: bool = false,
    search: bool = false,
    pdf: bool = false,
    pdf_matrix: bool = false,
    pdf_chars: bool = false,
    pdf_words: bool = false,
    extract: bool = false,
    echo_scorecard: bool = false,
});

#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DonsetchConfig {
    pub transport: TransportSection,
    pub mcp: McpSection,
    pub paths: PathsSection,
    pub state: StateSection,
    pub proxy: ProxySection,
    pub tls: TlsSection,
    pub persona: PersonaSection,
    pub cli: CliSection,
    pub fetch: FetchSection,
    pub bypass: BypassSection,
    pub search: SearchSection,
    pub browser: BrowserSection,
    pub debug: DebugSection,
    /// `[rules]`: the mechanism's own scalars plus the operator's
    /// `[rules.url."<pattern>"]` table. Comes from the file layer only;
    /// env reaches the scalars and nothing else.
    pub rules: crate::rules::RulesSection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    #[default]
    Stdio,
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouteMemory {
    Off,
    #[default]
    #[serde(alias = "readwrite")]
    ReadWrite,
    #[serde(alias = "readonly")]
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShadowFetch {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorMode {
    #[default]
    Auto,
    Never,
    Always,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum ConfigError {
    Env(String),
    File { path: String, message: String },
    Validate(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Env(m) => write!(f, "invalid env value: {m}"),
            ConfigError::File { path, message } => {
                write!(f, "invalid config file {path}: {message}")
            }
            ConfigError::Validate(m) => write!(f, "invalid config value: {m}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Clone)]
pub struct Loaded {
    pub config: DonsetchConfig,
    /// Non-fatal notes: ignored legacy values, unknown DONSETCH_* vars.
    pub warnings: Vec<String>,
    /// The file the TOML layer came from, if any.
    pub file: Option<std::path::PathBuf>,
    /// The fully layered tree, leaf origins intact (for `config show`).
    pub merged: config::Map<String, config::Value>,
}

impl Loaded {
    /// The origin of the leaf addressed by `segments`, one map key per
    /// segment and any depth: `["fetch", "h3"]`, or
    /// `["rules", "url", "example.com", "message"]` for a rule field
    /// (a key that contains dots is one segment). Only leaves carry an
    /// origin, so a rule is attributed per field, never per rule.
    /// `None` when the path does not exist or its leaf has no origin.
    pub fn origin_of_path(&self, segments: &[&str]) -> Option<&str> {
        let (first, rest) = segments.split_first()?;
        let mut node = self.merged.get(*first)?;
        for segment in rest {
            node = match &node.kind {
                config::ValueKind::Table(inner) => inner.get(*segment)?,
                _ => return None,
            };
        }
        node.origin()
    }

    /// Origin of a two-level `section.key` knob.
    fn origin_of(&self, path: &str) -> Option<&str> {
        let (section, key) = path.split_once('.')?;
        self.origin_of_path(&[section, key])
    }

    /// Legacy optional browser strings used presence semantics: even an
    /// empty value was supplied. Modern/file empty strings instead clear a
    /// lower override and restore discovery or the documented default.
    fn browser_string_is_supplied(&self, path: &str, value: &str, legacy_name: &str) -> bool {
        !value.is_empty() || self.origin_of(path) == Some(legacy_name)
    }

    /// A configured mirror wins by presence, including an explicit empty
    /// reset. Only an absent config leaf falls back to the ambient OS value.
    fn mirrored_os(
        &self,
        path: &str,
        configured: &str,
        ambient_name: &str,
    ) -> Option<std::ffi::OsString> {
        if self.origin_of(path).is_some() || !configured.is_empty() {
            Some(configured.into())
        } else {
            std::env::var_os(ambient_name)
        }
    }
}

/// Load the layered config from defaults + env + TOML file and validate it.
pub fn load() -> Result<Loaded, ConfigError> {
    load_inner(false)
}

/// Load config for `donsetch settings`: behaves identically to [`load`], except
/// an explicit `DONSETCH_CONFIG` path that does not exist yet starts from
/// defaults/env so `settings` can bootstrap that file on first save.
pub fn load_for_editor() -> Result<Loaded, ConfigError> {
    load_inner(true)
}

fn load_inner(allow_missing_explicit: bool) -> Result<Loaded, ConfigError> {
    let mut warnings = Vec::new();

    let mut file_layer: Option<config::Map<String, config::Value>> = None;
    let mut file_path: Option<std::path::PathBuf> = None;
    // The same words as every other boolean the loader reads: an
    // empty export or a value that is not a boolean keeps the file.
    let skip_file = match std::env::var("DONSETCH_NO_CONFIG_FILE") {
        Ok(raw) => match boolish(&raw) {
            Some(b) => b,
            None => {
                if !raw.trim().is_empty() {
                    warnings.push(format!(
                        "DONSETCH_NO_CONFIG_FILE={} is not a boolean (1/true/on/yes or 0/false/off/no); the config file stays in use",
                        raw.trim()
                    ));
                }
                false
            }
        },
        Err(_) => false,
    };
    if !skip_file {
        match toml_path() {
            Some(path) => match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let source = config::File::from_str(&text, config::FileFormat::Toml);
                    let mut map = source.collect().map_err(|e| ConfigError::File {
                        path: path.display().to_string(),
                        message: e.to_string(),
                    })?;
                    // from_str leaves origins unstamped: stamp every leaf
                    // with the file label so the display can name it.
                    restamp_origins(&mut map, &Some(format!("file:{}", path.display())));
                    file_layer = Some(map);
                    file_path = Some(path);
                }
                Err(e) if allow_missing_explicit && e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(ConfigError::File {
                        path: path.display().to_string(),
                        message: format!("unreadable ({e})"),
                    });
                }
            },
            None => {
                if !allow_missing_explicit
                    && let Some(explicit) = std::env::var_os("DONSETCH_CONFIG")
                {
                    return Err(ConfigError::File {
                        path: explicit.to_string_lossy().into_owned(),
                        message: "not found".into(),
                    });
                }
            }
        }
    } else if let Some(explicit) = std::env::var_os("DONSETCH_CONFIG") {
        return Err(ConfigError::Env(format!(
            "DONSETCH_NO_CONFIG_FILE=1 but DONSETCH_CONFIG={} is set; drop one of them",
            explicit.to_string_lossy()
        )));
    }

    let (legacy_map, legacy_warnings) = legacy_layer()?;
    warnings.extend(legacy_warnings);
    let (env_map, env_warnings, env_errors) = new_env_layer();
    warnings.extend(env_warnings);
    if let Some(e) = env_errors.first() {
        return Err(ConfigError::Env(e.clone()));
    }

    // Validate the file layer on its own so unknown keys, bad types and
    // out-of-policy values fail loudly with the file path attached,
    // exactly once.
    if let Some(file) = &file_layer {
        let path = file_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let source = deserialize_layer_table(file).map_err(|message| ConfigError::File {
            path: path.clone(),
            message: message.to_string(),
        })?;
        validate(&source).map_err(|message| ConfigError::File {
            path: path.clone(),
            message: message.to_string(),
        })?;
        validate_modern_http_token(&source.transport.token).map_err(|message| {
            ConfigError::File {
                path,
                message: message.to_string(),
            }
        })?;
    }

    // The config crate's builder does the layering: sources are added
    // bottom-up (defaults < legacy < file < new env) and each leaf of
    // the merged tree carries the origin of the layer that won it.
    // Presence is preserved by the builder, so a layer setting a field
    // back to its default value still wins and still owns the origin.
    let mut builder = config::Config::builder();
    builder = builder.add_source(
        config::Config::try_from(&DonsetchConfig::default())
            .map_err(|e| ConfigError::Env(format!("serializing defaults: {e}")))?,
    );
    if !legacy_map.is_empty() {
        builder = builder.add_source(MapSource(legacy_map));
    }
    if let Some(file) = file_layer {
        builder = builder.add_source(MapSource(file));
    }
    if !env_map.is_empty() {
        builder = builder.add_source(MapSource(env_map));
    }
    let merged = builder
        .build()
        .map_err(|e| ConfigError::Env(e.to_string()))?;
    let raw: DonsetchConfig = merged
        .clone()
        .try_deserialize()
        .map_err(|e| ConfigError::Env(e.to_string()))?;

    validate(&raw)?;
    Ok(Loaded {
        config: raw,
        warnings,
        file: file_path,
        merged: merged
            .collect()
            .map_err(|e| ConfigError::Env(e.to_string()))?,
    })
}

/// Recursively restamp every leaf origin in a layer map: used for the
/// TOML file (from_str leaves origins unstamped).
fn restamp_origins(map: &mut config::Map<String, config::Value>, origin: &Option<String>) {
    for value in map.values_mut() {
        if let config::ValueKind::Table(inner) = &mut value.kind {
            restamp_origins(inner, origin);
        }
        let kind = std::mem::replace(&mut value.kind, config::ValueKind::Nil);
        *value = config::Value::new(origin.as_ref(), kind);
    }
}

#[derive(Debug, Clone)]
struct MapSource(config::Map<String, config::Value>);
impl config::Source for MapSource {
    fn collect(&self) -> Result<config::Map<String, config::Value>, config::ConfigError> {
        Ok(self.0.clone())
    }
    fn clone_into_box(&self) -> Box<dyn config::Source + Send + Sync> {
        Box::new(self.clone())
    }
}

fn deserialize_layer_table(
    map: &config::Map<String, config::Value>,
) -> Result<DonsetchConfig, String> {
    let builder = config::Config::builder().add_source(MapSource(map.clone()));
    builder
        .build()
        .and_then(|c| c.try_deserialize::<DonsetchConfig>())
        .map_err(|e| e.to_string())
}

/// The file layer path: `DONSETCH_CONFIG` explicit, else the default
/// location when the file exists. `None` = no file layer.
fn toml_path() -> Option<std::path::PathBuf> {
    if let Some(explicit) = std::env::var_os("DONSETCH_CONFIG") {
        // An empty value names no file: treating it as unset gives
        // the conventional shell semantics instead of an error
        // about a blank path.
        if !explicit.is_empty() {
            return Some(std::path::PathBuf::from(explicit));
        }
    }
    // A unit test that did not name a file gets no file layer, never
    // the developer's own donsetch.toml: a local `[state]
    // no_disk_state = true` flipped the governor's persistence under
    // test, and any key in that file could shape a test the same way
    // (#305; the cache root got the same default in #299).
    #[cfg(test)]
    if true {
        return None;
    }
    let dir = dirs::config_dir()?;
    let path = dir.join("donsetch").join("donsetch.toml");
    path.is_file().then_some(path)
}

/// Typed TOML value for line-level writes into `donsetch.toml`.
#[derive(Debug, Clone, PartialEq)]
pub enum TomlEditValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<String>),
    /// Remove the key assignment from `[section]` so the setting falls back to
    /// its compiled default (or lower env layer).
    Unset,
}

impl TomlEditValue {
    fn to_toml_literal(&self) -> Option<String> {
        match self {
            Self::Bool(b) => Some(b.to_string()),
            Self::Int(n) => Some(n.to_string()),
            Self::Float(f) => {
                if !f.is_finite() {
                    return None;
                }
                let s = format!("{f}");
                if s.contains('.') || s.contains('e') || s.contains('E') {
                    Some(s)
                } else {
                    Some(format!("{s}.0"))
                }
            }
            Self::Str(s) => Some(toml_quote(s)),
            Self::List(items) => {
                let parts: Vec<String> = items.iter().map(|s| toml_quote(s)).collect();
                Some(format!("[{}]", parts.join(", ")))
            }
            Self::Unset => None,
        }
    }
}

fn toml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Resolve the writable `donsetch.toml` path (`DONSETCH_CONFIG` when set, else
/// `<config-dir>/donsetch/donsetch.toml`). Refuses when `DONSETCH_NO_CONFIG_FILE`
/// disables the file layer.
pub fn config_file_target() -> Result<std::path::PathBuf, String> {
    if legacy_flag("DONSETCH_NO_CONFIG_FILE") {
        return Err(
            "the file layer is disabled by DONSETCH_NO_CONFIG_FILE; unset it to persist settings"
                .into(),
        );
    }
    match std::env::var_os("DONSETCH_CONFIG") {
        Some(v) if !v.is_empty() => Ok(std::path::PathBuf::from(v)),
        _ => Ok(dirs::config_dir()
            .ok_or("no config directory on this platform")?
            .join("donsetch")
            .join("donsetch.toml")),
    }
}

/// Validate a candidate `donsetch.toml` document with the exact same parser and
/// schema rules `load()` enforces, before it ever touches disk.
fn validate_toml_document(text: &str) -> Result<DonsetchConfig, String> {
    let source = config::File::from_str(text, config::FileFormat::Toml);
    let map = source.collect().map_err(|e| e.to_string())?;
    let parsed = deserialize_layer_table(&map)?;
    validate(&parsed).map_err(|e| e.to_string())?;
    validate_modern_http_token(&parsed.transport.token).map_err(str::to_string)?;
    Ok(parsed)
}

fn write_validated_toml(path: &std::path::Path, updated: &str) -> Result<(), String> {
    validate_toml_document(updated)?;
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("donsetch.toml");
    let tmp = parent.join(format!(".{file_name}.{}.{nanos}.tmp", std::process::id()));
    write_private(&tmp, updated.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot replace {}: {e}", path.display()));
    }
    Ok(())
}

/// Persist one or more typed settings into `donsetch.toml` in a single atomic,
/// validated write. Line-level edits preserve comments, formatting, and
/// unrelated tables verbatim.
pub fn set_file_values(
    updates: &[(&str, &str, TomlEditValue)],
) -> Result<std::path::PathBuf, String> {
    let path = config_file_target()?;
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let updated = apply_toml_edits(&existing, updates);
    write_validated_toml(&path, &updated)?;
    Ok(path)
}

/// Persist one boolean knob into the TOML file layer: the machinery
/// behind `donsetch proxy fetch|crawl on|off`. Resolution follows the
/// loader (`DONSETCH_CONFIG` when set, else the default location);
/// missing files and directories are created. The edit is line-level
/// (comments and every other line survive byte-for-byte) and the
/// write is atomic with owner-only permissions: the file can carry
/// proxy credentials.
pub fn set_file_bool(section: &str, key: &str, value: bool) -> Result<std::path::PathBuf, String> {
    set_file_values(&[(section, key, TomlEditValue::Bool(value))])
}

/// Insert or replace one `[rules.url."<pattern>"]` table in `donsetch.toml`
/// after validating the full resulting document (including `RuleSet::compile`).
pub fn upsert_file_rule(
    pattern: &str,
    rule: &crate::rules::UrlRule,
) -> Result<std::path::PathBuf, String> {
    let path = config_file_target()?;
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let updated = upsert_toml_rule(&existing, pattern, rule);
    write_validated_toml(&path, &updated)?;
    Ok(path)
}

/// Remove one `[rules.url."<pattern>"]` table from `donsetch.toml`.
pub fn remove_file_rule(pattern: &str) -> Result<std::path::PathBuf, String> {
    let path = config_file_target()?;
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(path),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let updated = remove_toml_rule(&existing, pattern);
    write_validated_toml(&path, &updated)?;
    Ok(path)
}

/// Line-level TOML edits: replace existing keys in place, insert missing keys
/// under their `[section]` header, append new sections when absent, or remove
/// keys on [`TomlEditValue::Unset`]. User comments and layout survive.
pub(crate) fn apply_toml_edits(text: &str, updates: &[(&str, &str, TomlEditValue)]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (section, key, value) in updates {
        let mut header_at: Option<usize> = None;
        let mut key_at: Option<usize> = None;
        let mut in_target = false;
        for (i, line) in lines.iter().enumerate() {
            match section_in_header(line) {
                Some(name) => {
                    in_target = name == *section;
                    if in_target && header_at.is_none() {
                        header_at = Some(i);
                    }
                }
                None => {
                    if in_target && key_at.is_none() && is_assignment(line, key) {
                        key_at = Some(i);
                    }
                }
            }
        }
        match value.to_toml_literal() {
            Some(lit) => {
                let canonical = format!("{key} = {lit}");
                match (key_at, header_at) {
                    (Some(k), _) => {
                        let end = assignment_end_line(&lines, k);
                        lines.splice(k..=end, [canonical]);
                    }
                    (None, Some(h)) => lines.insert(h + 1, canonical),
                    (None, None) => {
                        if lines.iter().any(|l| !l.trim().is_empty()) {
                            lines.push(String::new());
                        }
                        lines.push(format!("[{section}]"));
                        lines.push(canonical);
                    }
                }
            }
            None => {
                if let Some(k) = key_at {
                    let end = assignment_end_line(&lines, k);
                    lines.drain(k..=end);
                }
            }
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Find the inclusive last line index belonging to a TOML assignment starting
/// at `start_idx` (handles multi-line array values like `pool = [\n ...\n]`).
fn assignment_end_line(lines: &[String], start_idx: usize) -> usize {
    let mut depth = 0i32;
    for (offset, line) in lines[start_idx..].iter().enumerate() {
        let mut in_double = false;
        let mut in_single = false;
        let mut escaped = false;
        for ch in line.chars() {
            if in_double {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_double = false;
                }
                continue;
            }
            if in_single {
                if ch == '\'' {
                    in_single = false;
                }
                continue;
            }
            match ch {
                '#' => break,
                '"' => in_double = true,
                '\'' => in_single = true,
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 {
            return start_idx + offset;
        }
    }
    lines.len().saturating_sub(1)
}

fn rule_header_matches(line: &str, pattern: &str) -> bool {
    let Some(name) = section_in_header(line) else {
        return false;
    };
    let Some(rest) = name.strip_prefix("rules.url.") else {
        return false;
    };
    let rest = rest.trim();
    if rest == toml_quote(pattern) {
        return true;
    }
    if let Some(inner) = rest.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return inner == pattern;
    }
    rest == pattern
}

fn remove_toml_rule(text: &str, pattern: &str) -> String {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut skipping = false;
    for line in lines {
        if section_in_header(&line).is_some() {
            if rule_header_matches(&line, pattern) {
                skipping = true;
                continue;
            }
            skipping = false;
        }
        if !skipping {
            out.push(line);
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let mut res = out.join("\n");
    if !res.is_empty() {
        res.push('\n');
    }
    res
}

fn upsert_toml_rule(text: &str, pattern: &str, rule: &crate::rules::UrlRule) -> String {
    let mut base = remove_toml_rule(text, pattern);
    if !base.is_empty() && !base.ends_with("\n\n") {
        base.push('\n');
    }
    base.push_str(&format!("[rules.url.{}]\n", toml_quote(pattern)));
    base.push_str(&format!("enabled = {}\n", rule.enabled));
    let action = match rule.action {
        crate::rules::RuleAction::Allow => "allow",
        crate::rules::RuleAction::Deny => "deny",
    };
    base.push_str(&format!("action = \"{action}\"\n"));
    if let Some(msg) = &rule.message
        && !msg.trim().is_empty()
    {
        base.push_str(&format!("message = {}\n", toml_quote(msg)));
    }
    if rule.action == crate::rules::RuleAction::Deny {
        base.push_str(&format!("kind = \"{}\"\n", rule.kind.as_str()));
    }
    if let Some(reason) = &rule.reason
        && !reason.trim().is_empty()
    {
        base.push_str(&format!("reason = {}\n", toml_quote(reason)));
    }
    base
}

/// The line-level TOML edit behind [`set_file_bool`]: replace the
/// key inside its section when present, else insert under the section
/// header, else append the section. Pure text in, text out; no TOML
/// re-serialization, so user comments and layout survive.
#[cfg(test)]
fn set_toml_bool(text: &str, section: &str, key: &str, value: bool) -> String {
    apply_toml_edits(text, &[(section, key, TomlEditValue::Bool(value))])
}

/// `[name]` header -> `Some(name)`; table-array headers `[[name]]`,
/// quoted array elements `["item"]`, and non-headers -> `None`.
fn section_in_header(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix('[')?;
    if rest.starts_with('[') {
        return None;
    }
    // Find closing `]` outside quotes so `[rules.url."a]b"]` parses cleanly.
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut close_at = None;
    for (idx, ch) in rest.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            ']' => {
                close_at = Some(idx);
                break;
            }
            _ => {}
        }
    }
    let close = close_at?;
    let tail = rest[close + 1..].trim();
    if !tail.is_empty() && !tail.starts_with('#') {
        return None;
    }
    let name = rest[..close].trim();
    if name.is_empty() || name.starts_with('"') || name.starts_with('\'') {
        return None;
    }
    Some(name)
}

/// True for a `key = ...` assignment line: never a comment, never a
/// longer key that merely starts with `key`.
fn is_assignment(line: &str, key: &str) -> bool {
    let t = line.trim_start();
    !t.starts_with('#')
        && t.strip_prefix(key)
            .map(|rest| rest.trim_start().starts_with('='))
            .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Legacy env names
// ---------------------------------------------------------------------------

type VMap = config::Map<String, config::Value>;

fn put(map: &mut VMap, path: &str, value: config::ValueKind, origin: &str) {
    let mut parts = path.split('.');
    let head = match parts.next() {
        Some(p) => p,
        None => return,
    };
    let origin = Some(origin.to_string());
    let oref = origin.as_ref();
    match parts.next() {
        None => {
            map.insert(head.to_string(), config::Value::new(oref, value));
        }
        Some(key) => {
            let section = map
                .entry(head.to_string())
                .or_insert_with(|| config::Value::new(None, config::ValueKind::Table(VMap::new())));
            if let config::ValueKind::Table(inner) = &mut section.kind {
                inner.insert(key.to_string(), config::Value::new(oref, value));
            }
        }
    }
}

/// Legacy strict opt-in flag: only `1`, `true`, `on` count.
fn legacy_flag(name: &str) -> bool {
    env_flag_value(std::env::var_os(name).as_deref())
}

fn legacy_layer() -> Result<(VMap, Vec<String>), ConfigError> {
    let mut m = VMap::new();
    let mut warnings = Vec::new();
    let int_env = |name: &str| -> Option<i64> {
        std::env::var(name)
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
    };
    // Legacy numerics keep their historical soft semantics: a value
    // outside the sane range is ignored with a warning, never a hard
    // failure. (New-name env and TOML values stay strict.)
    let put_num = |map: &mut VMap,
                   warnings: &mut Vec<String>,
                   path: &str,
                   origin: &str,
                   n: i64,
                   lo: i64,
                   hi: i64| {
        if (lo..=hi).contains(&n) {
            put(map, path, n.into(), origin);
        } else {
            warnings.push(format!("ignoring {origin}={n}: out of range {lo}..={hi}"));
        }
    };

    // transport
    if std::env::var("DONSETCH_TRANSPORT").as_deref() == Ok("http") {
        put(
            &mut m,
            "transport.kind",
            "http".into(),
            "DONSETCH_TRANSPORT",
        );
    }
    if let Some(v) = std::env::var_os("DONSETCH_HTTP_HOST") {
        put(
            &mut m,
            "transport.host",
            v.to_string_lossy().into_owned().into(),
            "DONSETCH_HTTP_HOST",
        );
    }
    match int_env("DONSETCH_HTTP_PORT") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "transport.port",
            "DONSETCH_HTTP_PORT",
            n,
            1,
            65535,
        ),
        None if std::env::var_os("DONSETCH_HTTP_PORT").is_some() => {
            warnings.push("ignoring DONSETCH_HTTP_PORT: not a number".into())
        }
        None => {}
    }
    match std::env::var("DONSETCH_HTTP_TOKEN") {
        Ok(value) => put(
            &mut m,
            "transport.token",
            value.into(),
            "DONSETCH_HTTP_TOKEN",
        ),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(ConfigError::Env(
                "DONSETCH_HTTP_TOKEN: not valid UTF-8".into(),
            ));
        }
        Err(std::env::VarError::NotPresent) => {}
    }
    match int_env("DONSETCH_HTTP_TIMEOUT_SECS") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "transport.timeout_secs",
            "DONSETCH_HTTP_TIMEOUT_SECS",
            n,
            1,
            3600,
        ),
        None if std::env::var_os("DONSETCH_HTTP_TIMEOUT_SECS").is_some() => {
            warnings.push("ignoring DONSETCH_HTTP_TIMEOUT_SECS: not a number".into())
        }
        None => {}
    }
    if legacy_flag("DONSETCH_HTTP_CORS") {
        put(&mut m, "transport.cors", true.into(), "DONSETCH_HTTP_CORS");
    }

    // mcp
    if legacy_flag("DONSETCH_MCP_TEXT_ONLY") {
        put(
            &mut m,
            "mcp.text_only",
            true.into(),
            "DONSETCH_MCP_TEXT_ONLY",
        );
    }
    if let Some(v) = std::env::var_os("DONSETCH_URL_HANDLES") {
        // Historical semantics: every value except the exact string "off"
        // keeps url handles enabled.
        let on = v.to_str() != Some("off");
        put(&mut m, "mcp.url_handles", on.into(), "DONSETCH_URL_HANDLES");
    }

    // state
    if std::env::var_os("DONSEEK_NO_DISK_STATE").is_some() {
        put(
            &mut m,
            "state.no_disk_state",
            true.into(),
            "DONSEEK_NO_DISK_STATE",
        );
    }
    if legacy_flag("DONSETCH_NO_ROUTE_MEMORY") {
        put(
            &mut m,
            "state.route_memory",
            "off".into(),
            "DONSETCH_NO_ROUTE_MEMORY",
        );
    } else if legacy_flag("DONSETCH_ROUTE_MEMORY_READONLY") {
        put(
            &mut m,
            "state.route_memory",
            "read_only".into(),
            "DONSETCH_ROUTE_MEMORY_READONLY",
        );
    }
    // fetch
    if legacy_flag("DONSETCH_ALLOW_PRIVATE_EGRESS") {
        put(
            &mut m,
            "fetch.allow_private_egress",
            true.into(),
            "DONSETCH_ALLOW_PRIVATE_EGRESS",
        );
    }
    if legacy_flag("DONSETCH_H3") {
        put(&mut m, "fetch.h3", true.into(), "DONSETCH_H3");
    }
    if legacy_flag("DONSETCH_NO_H3") {
        put(&mut m, "fetch.h3", false.into(), "DONSETCH_NO_H3");
    }
    if legacy_flag("DONSETCH_NO_ALT_SVC") {
        put(&mut m, "fetch.alt_svc", false.into(), "DONSETCH_NO_ALT_SVC");
    }
    if legacy_flag("DONSETCH_SHADOW_FETCH") {
        put(
            &mut m,
            "fetch.shadow_fetch",
            "always".into(),
            "DONSETCH_SHADOW_FETCH",
        );
    }
    if legacy_flag("DONSETCH_NO_SHADOW_FETCH") {
        put(
            &mut m,
            "fetch.shadow_fetch",
            "never".into(),
            "DONSETCH_NO_SHADOW_FETCH",
        );
    }
    match int_env("DONSETCH_SHADOW_DEADLINE_MS") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "fetch.shadow_deadline_ms",
            "DONSETCH_SHADOW_DEADLINE_MS",
            n,
            1,
            60000,
        ),
        None if std::env::var_os("DONSETCH_SHADOW_DEADLINE_MS").is_some() => {
            warnings.push("ignoring DONSETCH_SHADOW_DEADLINE_MS: not a number".into())
        }
        None => {}
    }
    if legacy_flag("DONSETCH_NO_CRAWL_SHAPE") {
        put(
            &mut m,
            "fetch.crawl_shape",
            false.into(),
            "DONSETCH_NO_CRAWL_SHAPE",
        );
    }
    if legacy_flag("DONSETCH_NO_PREWARM") {
        put(&mut m, "fetch.prewarm", false.into(), "DONSETCH_NO_PREWARM");
    }
    match int_env("DONSETCH_PDF_MAX_MB") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "fetch.pdf_max_mb",
            "DONSETCH_PDF_MAX_MB",
            n,
            1,
            4096,
        ),
        None if std::env::var_os("DONSETCH_PDF_MAX_MB").is_some() => {
            warnings.push("ignoring DONSETCH_PDF_MAX_MB: not a number".into())
        }
        None => {}
    }
    if let Some(v) = std::env::var_os("DONSHEET_OCR") {
        // Historical semantics: every value except the exact string "off"
        // keeps OCR enabled.
        let on = v.to_str() != Some("off");
        put(&mut m, "fetch.ocr", on.into(), "DONSHEET_OCR");
    }
    match int_env("DONSHEET_OCR_MAX_PAGES") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "fetch.ocr_max_pages",
            "DONSHEET_OCR_MAX_PAGES",
            n,
            1,
            500,
        ),
        None if std::env::var_os("DONSHEET_OCR_MAX_PAGES").is_some() => {
            warnings.push("ignoring DONSHEET_OCR_MAX_PAGES: not a number".into())
        }
        None => {}
    }
    // adapters: any value set (even "0") disables, historically.
    if std::env::var_os("DONSETCH_NO_ADAPTERS").is_some() {
        put(
            &mut m,
            "fetch.adapters",
            false.into(),
            "DONSETCH_NO_ADAPTERS",
        );
    }
    if let Some(v) = std::env::var_os("DONSETCH_ADAPTER_DUMP") {
        put(
            &mut m,
            "fetch.adapter_dump_dir",
            v.to_string_lossy().into_owned().into(),
            "DONSETCH_ADAPTER_DUMP",
        );
    }

    // bypass
    if let Some(v) = std::env::var_os("DONSETCH_BYPASS") {
        // Historical semantics: enabled unless the value is a falsy off-word.
        let off = v
            .to_str()
            .map(|s| {
                ["0", "false", "off", "no", ""].contains(&s.trim().to_ascii_lowercase().as_str())
            })
            .unwrap_or(false);
        put(&mut m, "bypass.enabled", (!off).into(), "DONSETCH_BYPASS");
    }
    if let Some(v) = std::env::var_os("DONSETCH_UNLOCKER_ZONE") {
        put(
            &mut m,
            "bypass.zone",
            v.to_string_lossy().into_owned().into(),
            "DONSETCH_UNLOCKER_ZONE",
        );
    }
    match int_env("DONSETCH_BYPASS_MAX_DAILY") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "bypass.max_daily",
            "DONSETCH_BYPASS_MAX_DAILY",
            n,
            1,
            10000,
        ),
        None if std::env::var_os("DONSETCH_BYPASS_MAX_DAILY").is_some() => {
            warnings.push("ignoring DONSETCH_BYPASS_MAX_DAILY: not a number".into())
        }
        None => {}
    }
    match int_env("DONSETCH_BYPASS_TIMEOUT_SECS") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "bypass.timeout_secs",
            "DONSETCH_BYPASS_TIMEOUT_SECS",
            n,
            1,
            3600,
        ),
        None if std::env::var_os("DONSETCH_BYPASS_TIMEOUT_SECS").is_some() => {
            warnings.push("ignoring DONSETCH_BYPASS_TIMEOUT_SECS: not a number".into())
        }
        None => {}
    }
    if std::env::var("DONSETCH_BYPASS_RENDER")
        .is_ok_and(|v| ["1", "true", "on", "yes"].contains(&v.trim().to_ascii_lowercase().as_str()))
    {
        put(
            &mut m,
            "bypass.render",
            true.into(),
            "DONSETCH_BYPASS_RENDER",
        );
    }
    if let Some(v) = std::env::var_os("DONSETCH_BYPASS_ENDPOINT") {
        put(
            &mut m,
            "bypass.endpoint",
            v.to_string_lossy().into_owned().into(),
            "DONSETCH_BYPASS_ENDPOINT",
        );
    }
    if let Some(v) = std::env::var_os("DONSETCH_BYPASS_CACHE") {
        let off = v
            .to_str()
            .map(|s| {
                ["0", "false", "off", "no", ""].contains(&s.trim().to_ascii_lowercase().as_str())
            })
            .unwrap_or(false);
        put(
            &mut m,
            "bypass.cache",
            (!off).into(),
            "DONSETCH_BYPASS_CACHE",
        );
    }
    match int_env("DONSETCH_BYPASS_CACHE_TTL_SECS") {
        // Historically the TTL was applied after the cache off switch:
        // zero disabled the cache, while a valid positive TTL enabled it
        // again. Preserve that composition in this layer rather than in
        // the bypass consumer.
        Some(0) => put(
            &mut m,
            "bypass.cache",
            false.into(),
            "DONSETCH_BYPASS_CACHE_TTL_SECS",
        ),
        Some(n @ 1..=86400) => {
            put(
                &mut m,
                "bypass.cache",
                true.into(),
                "DONSETCH_BYPASS_CACHE_TTL_SECS",
            );
            put(
                &mut m,
                "bypass.cache_ttl_secs",
                n.into(),
                "DONSETCH_BYPASS_CACHE_TTL_SECS",
            );
        }
        Some(n) => warnings.push(format!(
            "ignoring DONSETCH_BYPASS_CACHE_TTL_SECS={n}: out of range 0..=86400"
        )),
        None if std::env::var_os("DONSETCH_BYPASS_CACHE_TTL_SECS").is_some() => {
            warnings.push("ignoring DONSETCH_BYPASS_CACHE_TTL_SECS: not a number".into())
        }
        None => {}
    }
    match int_env("DONSETCH_BYPASS_CACHE_MAX_ENTRIES") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "bypass.cache_max_entries",
            "DONSETCH_BYPASS_CACHE_MAX_ENTRIES",
            n,
            1,
            100000,
        ),
        None if std::env::var_os("DONSETCH_BYPASS_CACHE_MAX_ENTRIES").is_some() => {
            warnings.push("ignoring DONSETCH_BYPASS_CACHE_MAX_ENTRIES: not a number".into())
        }
        None => {}
    }

    // search
    if let Some(v) = std::env::var_os("DONSETCH_GOOGLE_PROFILE") {
        put(
            &mut m,
            "search.google_profile",
            v.to_string_lossy().into_owned().into(),
            "DONSETCH_GOOGLE_PROFILE",
        );
    }
    if std::env::var_os("DONSEEK_NO_TOPUP").is_some() {
        put(
            &mut m,
            "search.rerank_topup",
            false.into(),
            "DONSEEK_NO_TOPUP",
        );
    }
    match int_env("DONSEEK_RERANK_THREADS") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "search.rerank_threads",
            "DONSEEK_RERANK_THREADS",
            n,
            0,
            64,
        ),
        None if std::env::var_os("DONSEEK_RERANK_THREADS").is_some() => {
            warnings.push("ignoring DONSEEK_RERANK_THREADS: not a number".into())
        }
        None => {}
    }
    if let Some(v) = std::env::var_os("DONSETCH_BRIGHTDATA_ZONE") {
        put(
            &mut m,
            "search.brightdata_zone",
            v.to_string_lossy().into_owned().into(),
            "DONSETCH_BRIGHTDATA_ZONE",
        );
    }

    // browser
    if let Some(v) = std::env::var_os("DONGHOST_CHROME") {
        put(
            &mut m,
            "browser.chromium_path",
            v.to_string_lossy().into_owned().into(),
            "DONGHOST_CHROME",
        );
    }
    if legacy_flag("DONSETCH_NO_ROUTE_PROBES") {
        put(
            &mut m,
            "browser.route_probes",
            false.into(),
            "DONSETCH_NO_ROUTE_PROBES",
        );
    }
    match int_env("DONSETCH_PROBE_SCAN_SECS") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "browser.probe_scan_secs",
            "DONSETCH_PROBE_SCAN_SECS",
            n,
            1,
            3600,
        ),
        None if std::env::var_os("DONSETCH_PROBE_SCAN_SECS").is_some() => {
            warnings.push("ignoring DONSETCH_PROBE_SCAN_SECS: not a number".into())
        }
        None => {}
    }
    match int_env("DONSETCH_PROBE_STALE_SECS") {
        Some(n) => put_num(
            &mut m,
            &mut warnings,
            "browser.probe_stale_secs",
            "DONSETCH_PROBE_STALE_SECS",
            n,
            60,
            604800,
        ),
        None if std::env::var_os("DONSETCH_PROBE_STALE_SECS").is_some() => {
            warnings.push("ignoring DONSETCH_PROBE_STALE_SECS: not a number".into())
        }
        None => {}
    }
    if std::env::var_os("DONSETCH_LOGIN_FORCE").is_some() {
        put(
            &mut m,
            "browser.login_force",
            true.into(),
            "DONSETCH_LOGIN_FORCE",
        );
    }

    // proxy
    if legacy_flag("DONSETCH_NO_ENV_PROXY") {
        put(
            &mut m,
            "proxy.from_environment",
            false.into(),
            "DONSETCH_NO_ENV_PROXY",
        );
    }
    if let Ok(raw) = std::env::var("DONSEEK_PROXIES") {
        let oref = Some(&"DONSEEK_PROXIES".to_string());
        let pool = config::ValueKind::Array(
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| config::Value::new(oref, s))
                .collect(),
        );
        put(&mut m, "proxy.pool", pool, "DONSEEK_PROXIES");
    }
    if legacy_flag("DONSETCH_NO_EGRESS_PERSIST") {
        put(
            &mut m,
            "proxy.egress_persist",
            false.into(),
            "DONSETCH_NO_EGRESS_PERSIST",
        );
    }
    if legacy_flag("DONSETCH_FETCH_ROTATE") {
        put(
            &mut m,
            "proxy.fetch_rotate",
            true.into(),
            "DONSETCH_FETCH_ROTATE",
        );
    }
    if legacy_flag("DONSETCH_NO_FETCH_ROTATE") {
        put(
            &mut m,
            "proxy.fetch_rotate",
            false.into(),
            "DONSETCH_NO_FETCH_ROTATE",
        );
    }
    if legacy_flag("DONSETCH_NO_CRAWL_ROTATE") {
        put(
            &mut m,
            "proxy.crawl_rotate",
            false.into(),
            "DONSETCH_NO_CRAWL_ROTATE",
        );
    }
    if legacy_flag("DONSETCH_NO_QUALITY_PRIOR") {
        put(
            &mut m,
            "search.quality_prior",
            false.into(),
            "DONSETCH_NO_QUALITY_PRIOR",
        );
    }
    if legacy_flag("DONSETCH_OUTCOME_FEEDBACK") {
        put(
            &mut m,
            "search.outcome_feedback",
            true.into(),
            "DONSETCH_OUTCOME_FEEDBACK",
        );
    }
    if legacy_flag("DONSETCH_NO_SEARCH_EARLY") {
        put(
            &mut m,
            "search.search_early",
            false.into(),
            "DONSETCH_NO_SEARCH_EARLY",
        );
    }
    if legacy_flag("DONSETCH_NO_QUERY_COMPILE") {
        put(
            &mut m,
            "search.query_compile",
            false.into(),
            "DONSETCH_NO_QUERY_COMPILE",
        );
    }
    if legacy_flag("DONSETCH_NO_SERP_INSTANT") {
        put(
            &mut m,
            "search.serp_instant",
            false.into(),
            "DONSETCH_NO_SERP_INSTANT",
        );
    }
    if legacy_flag("DONSETCH_NO_MLDSA_SIGALGS") {
        put(
            &mut m,
            "tls.mldsa_sigalgs",
            false.into(),
            "DONSETCH_NO_MLDSA_SIGALGS",
        );
    }
    if legacy_flag("DONSETCH_NO_HOST_PACE_FILE") {
        put(
            &mut m,
            "fetch.host_pace_file",
            false.into(),
            "DONSETCH_NO_HOST_PACE_FILE",
        );
    }

    // debug
    if std::env::var_os("DONGHOST_DEBUG").is_some() {
        put(&mut m, "debug.ghost", true.into(), "DONGHOST_DEBUG");
    }
    if std::env::var_os("DONSEEK_DEBUG").is_some() {
        put(&mut m, "debug.search", true.into(), "DONSEEK_DEBUG");
    }
    if std::env::var_os("DONSHEET_DEBUG").is_some() {
        put(&mut m, "debug.pdf", true.into(), "DONSHEET_DEBUG");
    }
    if std::env::var_os("DONSHEET_DEBUG_MATRIX").is_some() {
        put(
            &mut m,
            "debug.pdf_matrix",
            true.into(),
            "DONSHEET_DEBUG_MATRIX",
        );
    }
    if std::env::var_os("DONSHEET_DEBUG_CHARS").is_some() {
        put(
            &mut m,
            "debug.pdf_chars",
            true.into(),
            "DONSHEET_DEBUG_CHARS",
        );
    }
    if std::env::var_os("DONSHEET_DEBUG_WORDS").is_some() {
        put(
            &mut m,
            "debug.pdf_words",
            true.into(),
            "DONSHEET_DEBUG_WORDS",
        );
    }
    if std::env::var_os("DONSIFT_DEBUG").is_some() {
        put(&mut m, "debug.extract", true.into(), "DONSIFT_DEBUG");
    }
    if legacy_flag("DONSETCH_DEBUG_ECHO") {
        put(
            &mut m,
            "debug.echo_scorecard",
            true.into(),
            "DONSETCH_DEBUG_ECHO",
        );
    }

    Ok((m, warnings))
}

// ---------------------------------------------------------------------------
// New env names: DONSETCH_<SECTION>__<KEY>
// ---------------------------------------------------------------------------

/// Field book: (section, key, kind, default display, description).
/// Single source of truth for env coercion, `config show` and the
/// generated markdown table.
pub(crate) type Fieldbook = [(
    &'static str,
    &'static str,
    FieldKind,
    &'static str,
    &'static str,
)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldKind {
    Str,
    Bool,
    Int,
    Float,
    List,
}

pub(crate) fn fieldbook() -> &'static Fieldbook {
    &[
        // transport
        (
            "transport",
            "kind",
            FieldKind::Str,
            "stdio",
            "stdio | http: which transport the daemon serves",
        ),
        (
            "transport",
            "host",
            FieldKind::Str,
            "127.0.0.1",
            "HTTP server bind address",
        ),
        (
            "transport",
            "port",
            FieldKind::Int,
            "8765",
            "HTTP server port",
        ),
        (
            "transport",
            "token",
            FieldKind::Str,
            "(empty)",
            "HTTP bearer token; empty = auth off; modern values use visible ASCII without whitespace",
        ),
        (
            "transport",
            "timeout_secs",
            FieldKind::Int,
            "300",
            "HTTP idle timeout in seconds",
        ),
        (
            "transport",
            "cors",
            FieldKind::Bool,
            "false",
            "send permissive CORS headers",
        ),
        // mcp
        (
            "mcp",
            "text_only",
            FieldKind::Bool,
            "true",
            "fold structuredContent into a leading [meta] text block for every client",
        ),
        (
            "mcp",
            "url_handles",
            FieldKind::Bool,
            "true",
            "return compact [H1] url handles in big results",
        ),
        // paths
        (
            "paths",
            "cache_dir",
            FieldKind::Str,
            "(platform default)",
            "override the cache/state root (fallback; env DONSETCH_CACHE_DIR still wins)",
        ),
        // state
        (
            "state",
            "no_disk_state",
            FieldKind::Bool,
            "false",
            "keep every persisted state in memory only (test hook)",
        ),
        (
            "state",
            "route_memory",
            FieldKind::Str,
            "readwrite",
            "off | readwrite | readonly: per-domain stealth route memory",
        ),
        // proxy
        (
            "proxy",
            "from_environment",
            FieldKind::Bool,
            "true",
            "honor ambient HTTP(S)_PROXY/ALL_PROXY/NO_PROXY",
        ),
        (
            "proxy",
            "remote_dns",
            FieldKind::Bool,
            "false",
            "send hostnames to trusted HTTP and SOCKS5 proxies that block private destinations",
        ),
        (
            "proxy",
            "http",
            FieldKind::Str,
            "(ambient)",
            "explicit HTTP proxy; beats the ambient var",
        ),
        (
            "proxy",
            "https",
            FieldKind::Str,
            "(ambient)",
            "explicit HTTPS proxy; beats the ambient var",
        ),
        (
            "proxy",
            "all",
            FieldKind::Str,
            "(ambient)",
            "explicit proxy for both schemes",
        ),
        (
            "proxy",
            "no_proxy",
            FieldKind::Str,
            "(ambient)",
            "comma list of hosts to bypass the proxy",
        ),
        (
            "proxy",
            "pool",
            FieldKind::List,
            "(empty)",
            "extra proxy pool lanes (config list; DONSEEK_PROXIES is comma-separated)",
        ),
        (
            "proxy",
            "egress_persist",
            FieldKind::Bool,
            "true",
            "persist proxy lane health across restarts",
        ),
        (
            "proxy",
            "fetch_rotate",
            FieldKind::Bool,
            "false",
            "use the pool for fetches, rotating on 429, 407, connection failure or timeout (`donsetch proxy fetch on`)",
        ),
        (
            "proxy",
            "crawl_rotate",
            FieldKind::Bool,
            "true",
            "use the pool for crawl requests. Forward proxies still apply when off (`donsetch proxy crawl off`)",
        ),
        // tls
        (
            "tls",
            "cert_file",
            FieldKind::Str,
            "(ambient)",
            "extra CA cert file (additive on top of the ambient set)",
        ),
        (
            "tls",
            "cert_dir",
            FieldKind::Str,
            "(ambient)",
            "extra CA cert directory (additive on top of the ambient set)",
        ),
        (
            "tls",
            "mldsa_sigalgs",
            FieldKind::Bool,
            "true",
            "advertise ML-DSA 44/65/87 in ClientHello signature_algorithms (Chrome 151 parity)",
        ),
        // persona
        (
            "persona",
            "timezone",
            FieldKind::Str,
            "(ambient TZ)",
            "timezone for persona headers",
        ),
        (
            "persona",
            "locale",
            FieldKind::Str,
            "(ambient LANG)",
            "locale for persona headers",
        ),
        // cli
        (
            "cli",
            "color",
            FieldKind::Str,
            "auto",
            "auto | never | always",
        ),
        // fetch
        (
            "fetch",
            "allow_private_egress",
            FieldKind::Bool,
            "false",
            "allow fetch to private/loopback addresses",
        ),
        (
            "fetch",
            "h3",
            FieldKind::Bool,
            "false",
            "retired in v5, no effect (accepted so older configs load)",
        ),
        (
            "fetch",
            "alt_svc",
            FieldKind::Bool,
            "true",
            "retired in v5, no effect (accepted so older configs load)",
        ),
        (
            "fetch",
            "shadow_fetch",
            FieldKind::Str,
            "auto",
            "retired in v5, no effect (accepted so older configs load)",
        ),
        (
            "fetch",
            "shadow_deadline_ms",
            FieldKind::Int,
            "3000",
            "retired in v5, no effect (accepted so older configs load)",
        ),
        (
            "fetch",
            "adapters",
            FieldKind::Bool,
            "true",
            "enable data-only site adapters",
        ),
        (
            "fetch",
            "adapter_dump_dir",
            FieldKind::Str,
            "(unset)",
            "dump raw adapter payloads here for plugin development",
        ),
        (
            "fetch",
            "crawl_shape",
            FieldKind::Bool,
            "true",
            "crawl result shaping",
        ),
        (
            "fetch",
            "prewarm",
            FieldKind::Bool,
            "true",
            "pre-warm URLs found by search",
        ),
        (
            "fetch",
            "pdf_max_mb",
            FieldKind::Int,
            "100",
            "max PDF size for extraction in MiB (1..=4096)",
        ),
        (
            "fetch",
            "pdf_max_pages",
            FieldKind::Int,
            "500",
            "max pages read per PDF (1..=10000)",
        ),
        (
            "fetch",
            "ocr",
            FieldKind::Bool,
            "true",
            "OCR arbitration for scanned PDFs",
        ),
        (
            "fetch",
            "ocr_max_pages",
            FieldKind::Int,
            "25",
            "max OCR pages per PDF (1..=500)",
        ),
        (
            "fetch",
            "ocr_threads",
            FieldKind::Int,
            "0",
            "intra-op threads per OCR ONNX session (0 = auto capped at 4, max 64)",
        ),
        (
            "fetch",
            "ocr_idle_secs",
            FieldKind::Int,
            "120",
            "idle seconds before unloading OCR ONNX sessions to reclaim memory and threads (0..=86400; 0 disables)",
        ),
        (
            "fetch",
            "resume_ttl_secs",
            FieldKind::Int,
            "7200",
            "legacy resume-token lifetime in seconds, unused by saved crawl jobs",
        ),
        (
            "fetch",
            "host_pace_file",
            FieldKind::Bool,
            "true",
            "cross-process per-host politeness file for crawls",
        ),
        (
            "fetch",
            "dns_cache_ttl_secs",
            FieldKind::Int,
            "30",
            "seconds a resolved name is reused in-process; 0 disables",
        ),
        // bypass
        (
            "bypass",
            "enabled",
            FieldKind::Bool,
            "true",
            "unlocker bypass lane",
        ),
        (
            "bypass",
            "zone",
            FieldKind::Str,
            "(unset)",
            "Bright Data unlocker zone name",
        ),
        (
            "bypass",
            "max_daily",
            FieldKind::Int,
            "50",
            "max bypass solves per day (1..=10000)",
        ),
        (
            "bypass",
            "timeout_secs",
            FieldKind::Int,
            "120",
            "bypass solve timeout in seconds",
        ),
        (
            "bypass",
            "render",
            FieldKind::Bool,
            "false",
            "render inside bypass solves",
        ),
        (
            "bypass",
            "endpoint",
            FieldKind::Str,
            "(production)",
            "unlocker endpoint override",
        ),
        (
            "bypass",
            "cache",
            FieldKind::Bool,
            "true",
            "persist bypass solutions",
        ),
        (
            "bypass",
            "cache_ttl_secs",
            FieldKind::Int,
            "21600",
            "bypass solution TTL in seconds",
        ),
        (
            "bypass",
            "cache_max_entries",
            FieldKind::Int,
            "200",
            "bypass solution cache size",
        ),
        // search
        (
            "search",
            "google_profile",
            FieldKind::Str,
            "(unset)",
            "Google web-light profile id",
        ),
        (
            "search",
            "rerank_topup",
            FieldKind::Bool,
            "true",
            "deprecated no-op (search carries no model)",
        ),
        (
            "search",
            "rerank_threads",
            FieldKind::Int,
            "0 (auto)",
            "deprecated no-op (search carries no model)",
        ),
        (
            "search",
            "parallel_mcp",
            FieldKind::Bool,
            "true",
            "include Parallel's anonymous keyless MCP search source for searches without a language override (set false to disable)",
        ),
        (
            "search",
            "keenable",
            FieldKind::Bool,
            "true",
            "include Keenable's keyless public search endpoint for searches without a language override (set false to disable)",
        ),
        (
            "search",
            "exa_mcp",
            FieldKind::Bool,
            "true",
            "include Exa's keyless public MCP search endpoint for searches without a language override (set false to disable)",
        ),
        (
            "search",
            "searxng_url",
            FieldKind::Str,
            "(unset)",
            "SearXNG or SearXNG-compatible (Degoog) base URL (http(s)://host:port) for direct HTTP JSON search without a plugin executable",
        ),
        (
            "search",
            "brightdata_zone",
            FieldKind::Str,
            "(unset)",
            "BYOK Bright Data search zone",
        ),
        (
            "search",
            "quality_prior",
            FieldKind::Bool,
            "true",
            "learned host quality from enrich success; small rank nudge",
        ),
        (
            "search",
            "learned_rank",
            FieldKind::Bool,
            "true",
            "rank code, how-to and shopping queries with the compiled-in linear model; false ranks every query by the family vote",
        ),
        (
            "search",
            "outcome_feedback",
            FieldKind::Bool,
            "false",
            "agent-outcome demotes (must_contain miss / content_ok=false); default off until soak",
        ),
        (
            "search",
            "search_early",
            FieldKind::Bool,
            "true",
            "cancel stragglers when ≥3 index families already agree on a top-3 URL",
        ),
        (
            "search",
            "query_compile",
            FieldKind::Bool,
            "true",
            "compile site:/filetype:/intitle: per-engine; strip from engines that ignore them",
        ),
        (
            "search",
            "timeout_ms",
            FieldKind::Int,
            "4000",
            "search fan-out timeout in ms (1000..=120000); scales soft/late marks and per-lane budgets",
        ),
        (
            "search",
            "sequential",
            FieldKind::Bool,
            "false",
            "run search lanes one at a time with no early stop until every planned engine gets a turn (for slow links)",
        ),
        (
            "search",
            "wave_size",
            FieldKind::Int,
            "3",
            "general search engines launched in the initial parallel wave (1..=8; 1 runs one engine at a time)",
        ),
        (
            "search",
            "request_budget",
            FieldKind::Int,
            "6",
            "maximum search lanes asked per query (1..=20); extra lanes report not-asked",
        ),
        (
            "search",
            "tie_window",
            FieldKind::Float,
            "0.0",
            "lexical tie-break share (0.0..=1.0) where the compiled linear model does not rank",
        ),
        (
            "search",
            "serp_instant",
            FieldKind::Bool,
            "false",
            "extract byte-derived featured/instant/knowledge answers from SERP HTML",
        ),
        (
            "search",
            "enrich",
            FieldKind::Bool,
            "false",
            "fetch top search result pages to replace SERP snippets with page title and description",
        ),
        // browser
        (
            "browser",
            "chromium_path",
            FieldKind::Str,
            "(discovery)",
            "explicit Chromium/Chrome binary path",
        ),
        (
            "browser",
            "cdp_url",
            FieldKind::Str,
            "(unset)",
            "isolated CDP endpoint sharing Donsetch’s loopback network for web_screenshot",
        ),
        (
            "browser",
            "playwright_path",
            FieldKind::Str,
            "(ambient)",
            "extra Playwright browsers root",
        ),
        (
            "browser",
            "route_probes",
            FieldKind::Bool,
            "true",
            "background route probing",
        ),
        (
            "browser",
            "probe_scan_secs",
            FieldKind::Int,
            "120",
            "probe scan interval in seconds",
        ),
        (
            "browser",
            "probe_stale_secs",
            FieldKind::Int,
            "21600",
            "probe result staleness in seconds",
        ),
        (
            "browser",
            "login_force",
            FieldKind::Bool,
            "false",
            "run login flows headless even without a display",
        ),
        (
            "browser",
            "tier",
            FieldKind::Str,
            "auto",
            "tier 2: auto renders a walled or shell page once in an owned browser; off never starts one",
        ),
        (
            "browser",
            "lanes",
            FieldKind::Int,
            "2",
            "tier-2 browsers kept (1..=4); each serves one page at a time",
        ),
        (
            "browser",
            "idle_secs",
            FieldKind::Int,
            "300",
            "seconds before a lane's browser shuts down (0 = process lifetime)",
        ),
        (
            "browser",
            "deadline_floor_ms",
            FieldKind::Int,
            "3000",
            "never start a browser with less than this left on the caller's deadline",
        ),
        (
            "browser",
            "render_ttl_secs",
            FieldKind::Int,
            "900",
            "seconds a rendered page is served before the next read asks again (0 = always)",
        ),
        (
            "browser",
            "harvest",
            FieldKind::Str,
            "auto",
            "harvest a render's evidence for local reads (auto | off)",
        ),
        (
            "browser",
            "seed",
            FieldKind::Str,
            "auto",
            "seed a lane's profile from the seasoned Bladebro profile (auto | fresh)",
        ),
        (
            "browser",
            "bladebro_path",
            FieldKind::Str,
            "(PATH)",
            "the bladebro binary; empty finds it on PATH",
        ),
        // debug
        (
            "debug",
            "ghost",
            FieldKind::Bool,
            "false",
            "ghost/transport debug logging",
        ),
        (
            "debug",
            "search",
            FieldKind::Bool,
            "false",
            "search debug logging",
        ),
        (
            "debug",
            "pdf",
            FieldKind::Bool,
            "false",
            "pdf debug logging",
        ),
        (
            "debug",
            "pdf_matrix",
            FieldKind::Bool,
            "false",
            "pdf matrix debug",
        ),
        (
            "debug",
            "pdf_chars",
            FieldKind::Bool,
            "false",
            "pdf char dump",
        ),
        (
            "debug",
            "pdf_words",
            FieldKind::Bool,
            "false",
            "pdf word dump",
        ),
        (
            "debug",
            "extract",
            FieldKind::Bool,
            "false",
            "extraction debug logging",
        ),
        (
            "debug",
            "echo_scorecard",
            FieldKind::Bool,
            "false",
            "scorecard echo debug",
        ),
        // rules: the scalars only. The `[rules.url."<pattern>"]` table
        // has operator-chosen keys, which a flat (section, key) row
        // cannot describe, so it stays out of this table.
        ("rules", "mode", FieldKind::Str, "enforce", "enforce | off"),
        (
            "rules",
            "crawl_denied_urls_per_rule",
            FieldKind::Int,
            "20",
            "URLs listed per rule in a crawl's denied section; 0 = none",
        ),
    ]
}

const RESERVED_VARS: &[&str] = &[
    "DONSETCH_CACHE_DIR",
    "DONSETCH_CONFIG",
    "DONSETCH_NO_CONFIG_FILE",
    "DONSETCH_MCP_CLIENT_NAME", // supervisor → child, see mcp::supervisor
    "DONSETCH_PLUGIN",
    "DONSETCH_DEBUG",
    "DONSETCH_NO_UPDATE_CHECK",
    // Opt-out switch for any human-facing CLI sponsor mention. Kept
    // reserved even when no CLI sponsor is active so existing shell
    // profiles do not emit config warnings and future placements
    // honor it immediately.
    "DONSETCH_NO_SPONSOR",
    "DONSETCH_INSTALL_TAG",
    "DONSETCH_RELEASES_BASE",
    "DONSETCH_SKIP_DOWNLOAD",
    "DONSETCH_BINARY",
    "DONSETCH_AUTO_BLADEBRO",
    "DONSETCH_NO_AUTO_BLADEBRO",
    "DONSETCH_BLADEBRO_RELEASES_BASE",
    "DONSETCH_BLADEBRO_TAG",
    "DONSETCH_BLADEBRO_INSTALL_DIR",
    "DONSETCH_FORCE_GLIBC",
    "BLESS_MCP_FIXTURES",
    // Build metadata baked by build.rs. cargo passes these in the env it
    // runs the binary with, so `cargo run` printed "ignoring
    // DONSETCH_FEATURES: expected DONSETCH_<SECTION>__<KEY>" for each
    // one. They are not knobs and never were (#258).
    "DONSETCH_FEATURES",
    "DONSETCH_GIT_HASH",
    "DONSETCH_PDFIUM",
    "DONSETCH_TARGET",
];

const LEGACY_VARS: &[&str] = &[
    "DONSETCH_TRANSPORT",
    "DONSETCH_HTTP_HOST",
    "DONSETCH_HTTP_PORT",
    "DONSETCH_HTTP_TOKEN",
    "DONSETCH_HTTP_TIMEOUT_SECS",
    "DONSETCH_HTTP_CORS",
    "DONSETCH_MCP_TEXT_ONLY",
    "DONSETCH_URL_HANDLES",
    "DONSEEK_NO_DISK_STATE",
    "DONSETCH_NO_ROUTE_MEMORY",
    "DONSETCH_ROUTE_MEMORY_READONLY",
    "DONSETCH_ALLOW_PRIVATE_EGRESS",
    "DONSETCH_H3",
    "DONSETCH_NO_H3",
    "DONSETCH_NO_ALT_SVC",
    "DONSETCH_SHADOW_FETCH",
    "DONSETCH_NO_SHADOW_FETCH",
    "DONSETCH_SHADOW_DEADLINE_MS",
    "DONSETCH_NO_ENV_PROXY",
    "DONSEEK_PROXIES",
    "DONSETCH_NO_EGRESS_PERSIST",
    "DONSETCH_FETCH_ROTATE",
    "DONSETCH_NO_FETCH_ROTATE",
    "DONSETCH_NO_CRAWL_ROTATE",
    "DONSETCH_NO_ADAPTERS",
    "DONSETCH_ADAPTER_DUMP",
    "DONSETCH_NO_CRAWL_SHAPE",
    "DONSETCH_NO_PREWARM",
    "DONSETCH_PDF_MAX_MB",
    "DONSHEET_OCR",
    "DONSHEET_OCR_MAX_PAGES",
    "DONSETCH_UNLOCKER_ZONE",
    "DONSETCH_BYPASS_MAX_DAILY",
    "DONSETCH_BYPASS_TIMEOUT_SECS",
    "DONSETCH_BYPASS_RENDER",
    "DONSETCH_BYPASS_ENDPOINT",
    "DONSETCH_BYPASS_CACHE",
    "DONSETCH_BYPASS_CACHE_TTL_SECS",
    "DONSETCH_BYPASS_CACHE_MAX_ENTRIES",
    "DONSETCH_GOOGLE_PROFILE",
    "DONSEEK_NO_TOPUP",
    "DONSEEK_RERANK_THREADS",
    "DONSETCH_BRIGHTDATA_ZONE",
    "DONGHOST_CHROME",
    "DONSETCH_NO_ROUTE_PROBES",
    "DONSETCH_PROBE_SCAN_SECS",
    "DONSETCH_PROBE_STALE_SECS",
    "DONSETCH_LOGIN_FORCE",
    "DONGHOST_DEBUG",
    "DONSEEK_DEBUG",
    "DONSHEET_DEBUG",
    "DONSHEET_DEBUG_MATRIX",
    "DONSHEET_DEBUG_CHARS",
    "DONSHEET_DEBUG_WORDS",
    "DONSIFT_DEBUG",
    "DONSETCH_DEBUG_ECHO",
    "DONSETCH_NO_SEARCH_EARLY",
    "DONSETCH_NO_QUERY_COMPILE",
    "DONSETCH_NO_SERP_INSTANT",
    "DONSETCH_NO_QUALITY_PRIOR",
    "DONSETCH_OUTCOME_FEEDBACK",
    "DONSETCH_NO_MLDSA_SIGALGS",
    "DONSETCH_NO_HOST_PACE_FILE",
    "DONSETCH_BYPASS",
];

/// Every legacy knob still set in the environment (for doctor + show).
pub(crate) fn legacy_vars_in_env() -> Vec<&'static str> {
    LEGACY_VARS
        .iter()
        .copied()
        .filter(|name| std::env::var_os(name).is_some())
        .collect()
}

fn boolish(value: &str) -> Option<bool> {
    let v = value.trim();
    for on in ["1", "true", "on", "yes", "y"] {
        if v.eq_ignore_ascii_case(on) {
            return Some(true);
        }
    }
    for off in ["0", "false", "off", "no", "n"] {
        if v.eq_ignore_ascii_case(off) {
            return Some(false);
        }
    }
    None
}

fn new_env_layer() -> (VMap, Vec<String>, Vec<String>) {
    new_env_layer_from(std::env::vars_os())
}

struct ModernEnvValue {
    name: String,
    value: std::ffi::OsString,
    kind: FieldKind,
}

/// Parse one immutable environment snapshot. Keeping collection outside the
/// parser makes collision behavior testable without relying on the platform's
/// environment iteration order.
fn new_env_layer_from(
    snapshot: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> (VMap, Vec<String>, Vec<String>) {
    let mut map = VMap::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    let mut recognized = std::collections::BTreeMap::<String, Vec<ModernEnvValue>>::new();

    for (name, value) in snapshot {
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("DONSETCH_") || name == "DONSETCH_" {
            continue;
        }
        if RESERVED_VARS.contains(&name) || LEGACY_VARS.contains(&name) {
            continue;
        }
        let path = name["DONSETCH_".len()..].to_ascii_lowercase();
        let parts: Vec<&str> = path.split("__").collect();
        // Rules come from the file layer only. A name under `rules` that
        // is not one of its fieldbook scalars is an error rather than the
        // generic "ignoring" warning: a rule the operator believes is set
        // must not be dropped quietly. Checked before the segment count
        // so a three-segment name gets this message, not the generic one.
        if parts[0] == "rules"
            && !(parts.len() == 2
                && fieldbook()
                    .iter()
                    .any(|(s, k, _, _, _)| *s == "rules" && *k == parts[1]))
        {
            errors.push(format!(
                "{name}: rules cannot be set through the environment.\n\nPut them in donsetch.toml as [rules.url.\"<pattern>\"]."
            ));
            continue;
        }
        let (section, key) = if parts.len() == 2 {
            (parts[0], parts[1])
        } else {
            warnings.push(format!(
                "ignoring {name}: expected DONSETCH_<SECTION>__<KEY>"
            ));
            continue;
        };
        let kind = fieldbook()
            .iter()
            .find(|(s, k, _, _, _)| *s == section && *k == key)
            .map(|entry| entry.2);
        let Some(kind) = kind else {
            warnings.push(format!(
                "ignoring {name}: unknown knob (see `donsetch config show`)"
            ));
            continue;
        };
        let canonical = format!("{section}.{key}");
        recognized
            .entry(canonical)
            .or_default()
            .push(ModernEnvValue {
                name: name.to_string(),
                value,
                kind,
            });
    }

    for (canonical, mut entries) in recognized {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if entries.len() > 1 {
            let mut names = entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>();
            names.dedup();
            errors.push(format!(
                "{} map to the same key {canonical}; set only one",
                names.join(", ")
            ));
            continue;
        }

        let ModernEnvValue { name, value, kind } = entries.pop().expect("recognized env entry");
        let Some(value) = value.to_str() else {
            if canonical == "transport.token" {
                errors.push(format!("{name}: {MODERN_HTTP_TOKEN_REQUIREMENT}"));
            } else {
                errors.push(format!("{name} contains a non-UTF-8 value"));
            }
            continue;
        };
        if canonical == "transport.token"
            && let Err(message) = validate_modern_http_token(value)
        {
            errors.push(format!("{name}: {message}"));
            continue;
        }
        let vkind = match kind {
            FieldKind::Str => config::ValueKind::String(value.to_string()),
            FieldKind::Bool => match boolish(value) {
                Some(b) => b.into(),
                None => {
                    errors.push(format!(
                        "{name} is not a boolean (1/true/on/yes/0/false/off/no)"
                    ));
                    continue;
                }
            },
            FieldKind::Int => match value.trim().parse::<i64>() {
                Ok(n) => n.into(),
                Err(_) => {
                    errors.push(format!("{name} is not an integer"));
                    continue;
                }
            },
            FieldKind::Float => match value.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => n.into(),
                _ => {
                    errors.push(format!("{name} is not a finite number"));
                    continue;
                }
            },
            FieldKind::List => value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .into(),
        };
        put(&mut map, &canonical, vkind, &name);
    }

    warnings.sort();
    errors.sort();
    (map, warnings, errors)
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

fn validate(c: &DonsetchConfig) -> Result<(), ConfigError> {
    let err = |msg: String| Err(ConfigError::Validate(msg));
    if c.transport.port == 0 {
        return err("transport.port = 0 (valid 1..=65535)".into());
    }
    if c.transport.timeout_secs == 0 || c.transport.timeout_secs > 3600 {
        return err("transport.timeout_secs must be 1..=3600".into());
    }
    if c.bypass.max_daily == 0 || c.bypass.max_daily > 10_000 {
        return err("bypass.max_daily must be 1..=10_000".into());
    }
    if c.bypass.timeout_secs == 0 || c.bypass.timeout_secs > 3600 {
        return err("bypass.timeout_secs must be 1..=3600".into());
    }
    if c.bypass.cache_ttl_secs == 0 || c.bypass.cache_ttl_secs > 86_400 {
        return err("bypass.cache_ttl_secs must be 1..=86_400".into());
    }
    if c.bypass.cache_max_entries == 0 || c.bypass.cache_max_entries > 100_000 {
        return err("bypass.cache_max_entries must be 1..=100_000".into());
    }
    if !(1..=4096).contains(&c.fetch.pdf_max_mb) {
        return err("fetch.pdf_max_mb must be 1..=4096".into());
    }
    if !(1..=10000).contains(&c.fetch.pdf_max_pages) {
        return err("fetch.pdf_max_pages must be 1..=10000".into());
    }
    if c.fetch.ocr_max_pages == 0 || c.fetch.ocr_max_pages > 500 {
        return err("fetch.ocr_max_pages must be 1..=500".into());
    }
    if c.fetch.ocr_threads > 64 {
        return err("fetch.ocr_threads must be 0..=64".into());
    }
    if c.fetch.ocr_idle_secs > 86_400 {
        return err("fetch.ocr_idle_secs must be 0..=86400".into());
    }
    if c.fetch.shadow_deadline_ms == 0 || c.fetch.shadow_deadline_ms > 60_000 {
        return err("fetch.shadow_deadline_ms must be 1..=60_000".into());
    }
    if !(1_000..=120_000).contains(&c.search.timeout_ms) {
        return err("search.timeout_ms must be 1000..=120000".into());
    }
    if !(1..=8).contains(&c.search.wave_size) {
        return err("search.wave_size must be 1..=8".into());
    }
    if !(1..=20).contains(&c.search.request_budget) {
        return err("search.request_budget must be 1..=20".into());
    }
    if !c.search.tie_window.is_finite() || !(0.0..=1.0).contains(&c.search.tie_window) {
        return err("search.tie_window must be 0.0..=1.0".into());
    }
    let searxng = c.search.searxng_url.trim();
    if !searxng.is_empty() {
        let parsed = url::Url::parse(searxng).map_err(|_| {
            ConfigError::Validate(format!(
                "search.searxng_url must be a valid http(s):// URL (got {:?})",
                mask_url_credentials(searxng)
            ))
        })?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            return err(format!(
                "search.searxng_url must use http:// or https:// with a host (got {:?})",
                mask_url_credentials(searxng)
            ));
        }
    }
    if !(1..=4).contains(&c.browser.lanes) {
        return err("browser.lanes must be 1..=4".into());
    }
    if c.browser.probe_scan_secs == 0 || c.browser.probe_scan_secs > 3600 {
        return err("browser.probe_scan_secs must be 1..=3600".into());
    }
    if c.browser.probe_stale_secs < 60 || c.browser.probe_stale_secs > 604_800 {
        return err("browser.probe_stale_secs must be 60..=604800".into());
    }
    let cdp = c.browser.cdp_url.trim();
    if !cdp.is_empty() {
        let parsed = url::Url::parse(cdp).map_err(|_| {
            ConfigError::Validate(format!(
                "browser.cdp_url must be a valid http(s):// or ws(s):// URL (got {:?})",
                mask_url_credentials(cdp)
            ))
        })?;
        if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") || !parsed.has_host() {
            return err(format!(
                "browser.cdp_url must use http(s):// or ws(s):// with a host (got {:?})",
                mask_url_credentials(cdp)
            ));
        }
    }
    if c.rules.crawl_denied_urls_per_rule > 200 {
        return err("rules.crawl_denied_urls_per_rule must be 0..=200".into());
    }
    // Every rule key compiles here, whatever `rules.mode` says: a bad key
    // is a fault in the file and fails the load either way.
    if let Err(message) = crate::rules::RuleSet::compile(&c.rules) {
        return err(message);
    }
    Ok(())
}

/// Resolve the exact bearer-token contract used by the HTTP transport.
/// Empty means auth off; every non-empty loaded value remains auth-on and is
/// compared byte-for-byte for backward compatibility.
pub(crate) fn configured_http_token(token: &str) -> Option<&str> {
    (!token.is_empty()).then_some(token)
}

/// Modern sources are strict: an explicit empty string disables auth, while
/// configured tokens must fit safely and unambiguously in an HTTP header.
/// Never include the token itself in the error returned to diagnostics.
const MODERN_HTTP_TOKEN_REQUIREMENT: &str =
    "transport.token must be empty or contain only visible ASCII without whitespace";

fn validate_modern_http_token(token: &str) -> Result<(), &'static str> {
    if configured_http_token(token)
        .is_some_and(|token| !token.bytes().all(|byte| byte.is_ascii_graphic()))
    {
        return Err(MODERN_HTTP_TOKEN_REQUIREMENT);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Show: origins, human table, markdown table
// ---------------------------------------------------------------------------

fn value_of(c: &DonsetchConfig, section: &str, key: &str) -> String {
    let json = serde_json::to_value(c).unwrap_or(serde_json::Value::Null);
    match json.get(section).and_then(|s| s.get(key)) {
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::String(s)) => format!("\"{s}\""),
        Some(serde_json::Value::Array(a)) => {
            let parts: Vec<String> = a
                .iter()
                .map(|v| match v {
                    serde_json::Value::String(s) => format!("\"{s}\""),
                    other => other.to_string(),
                })
                .collect();
            format!("[{}]", parts.join(", "))
        }
        _ => "(unknown)".into(),
    }
}

/// (section, key, current value, origin) for every documented knob:
/// the origin comes straight off each leaf of the merged tree (the
/// builder stamps which layer won), the value from the typed struct.
pub fn origins(
    merged: &config::Map<String, config::Value>,
    c: &DonsetchConfig,
) -> Vec<(&'static str, &'static str, String, String)> {
    let mut out = Vec::new();
    for (section, key, _, _, _) in fieldbook() {
        let section = *section;
        let key = *key;
        let origin = merged
            .get(section)
            .and_then(|v| match &v.kind {
                config::ValueKind::Table(inner) => inner.get(key),
                _ => None,
            })
            .and_then(config::Value::origin)
            .map(str::to_string)
            .unwrap_or_else(|| "default".to_string());
        out.push((section, key, value_of(c, section, key), origin));
    }
    out
}

/// Knobs whose values can carry credentials. Proxy URLs embed
/// user:password and remote service URLs (`searxng_url`, `cdp_url`) can
/// carry Basic Auth or query tokens; `config show` masks the secret part
/// so terminal scrollback and pasted bug reports never leak it.
fn is_secret(section: &str, key: &str) -> bool {
    matches!(
        (section, key),
        ("transport", "token")
            | ("proxy", "http" | "https" | "all" | "pool")
            | ("search", "searxng_url")
            | ("browser", "cdp_url")
    )
}

/// Mask embedded userinfo (`scheme://user:pass@host` -> `scheme://***@host`)
/// and sensitive query parameters (`token`, `api_key`, `key`, `password`,
/// `secret`, `auth`) in a URL before displaying it in `config show`, `doctor`,
/// `status`, or error messages.
pub(crate) fn mask_url_credentials(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let masked = mask_url_secret(trimmed);
    let Ok(mut parsed) = url::Url::parse(&masked) else {
        return masked;
    };
    if parsed.query().is_none() {
        return masked;
    }
    let mut changed = false;
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            if matches!(
                kl.as_str(),
                "token" | "api_key" | "apikey" | "key" | "password" | "passwd" | "secret" | "auth"
            ) && !v.is_empty()
            {
                changed = true;
                (k.into_owned(), "***".to_string())
            } else {
                (k.into_owned(), v.into_owned())
            }
        })
        .collect();
    if !changed {
        return masked;
    }
    let q = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    parsed.set_query(Some(&q));
    // Re-apply mask_url_secret in case Url re-encoded `***` in userinfo.
    mask_url_secret(parsed.as_str())
}

/// Mask the userinfo of a URL credential: scheme://user:pass@host
/// becomes scheme://***@host. Values without userinfo are not
/// secrets and show as-is; bare non-URL values (never expected in
/// these fields) mask fully rather than risk a leak.
fn mask_url_secret(url: &str) -> String {
    // A real scheme is [a-z][a-z0-9+.-]* before "://" with no '@'
    // and no ':' inside the prefix. Checking the prefix matters: a
    // scheme-less pool entry whose PASSWORD contains "://"
    // ("user:p://ss@host") used to misfire the find("://")
    // heuristic and print the username plus a password prefix.
    let scheme_end = url.find("://").filter(|i| {
        let prefix = &url[..*i];
        !prefix.is_empty()
            && prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            && prefix
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
    });
    if let Some(scheme_end) = scheme_end {
        let rest = &url[scheme_end + 3..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some(at) = authority.rfind('@') {
            return format!("{}://***@{}", &url[..scheme_end], &rest[at + 1..]);
        }
        return url.to_string();
    }
    if url.is_empty() {
        String::new()
    } else {
        "***".to_string()
    }
}

/// `config show` display form for one knob: value_of output for
/// everything, credentials masked for the secret proxy fields.
fn masked_value(c: &DonsetchConfig, section: &str, key: &str, shown: String) -> String {
    if !is_secret(section, key) {
        return shown;
    }
    if section == "transport" {
        return if c.transport.token.is_empty() {
            shown
        } else {
            "\"***\"".to_string()
        };
    }
    if key == "pool" {
        let masked = c
            .proxy
            .pool
            .iter()
            .map(|p| format!("\"{}\"", mask_url_secret(p)))
            .collect::<Vec<_>>()
            .join(", ");
        return format!("[{masked}]");
    }
    if section == "search" && key == "searxng_url" {
        return format!("\"{}\"", mask_url_credentials(&c.search.searxng_url));
    }
    if section == "browser" && key == "cdp_url" {
        return format!("\"{}\"", mask_url_credentials(&c.browser.cdp_url));
    }
    let raw = match key {
        "http" => c.proxy.http.as_str(),
        "https" => c.proxy.https.as_str(),
        _ => c.proxy.all.as_str(),
    };
    format!("\"{}\"", mask_url_secret(raw))
}

/// Human-readable `config show` output: every knob, value, source.
pub fn show_text(loaded: &Loaded) -> String {
    let mut out = String::new();
    if let Some(path) = &loaded.file {
        out.push_str(&format!("config file: {}\n", path.display()));
    } else {
        out.push_str("config file: (none, using env + defaults)\n");
    }
    let legacy = legacy_vars_in_env();
    if !legacy.is_empty() {
        out.push_str(&format!(
            "legacy env vars detected: {} (still honored; migrate to the keys in `donsetch config show --legacy`)\n",
            legacy.join(", ")
        ));
    }
    out.push('\n');
    let rows = origins(&loaded.merged, &loaded.config);
    let mut last_section = "";
    for (section, key, value, origin) in rows {
        if section != last_section {
            if !last_section.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[{section}]\n"));
            last_section = section;
        }
        out.push_str(&format!(
            "  {key:<18} = {} ({origin})\n",
            masked_value(&loaded.config, section, key, value)
        ));
    }
    out
}

/// The knob reference table as markdown (single source: this file).
pub fn show_markdown() -> String {
    let mut out = String::new();
    let mut last_section = "";
    for (section, key, kind, default, doc) in fieldbook() {
        let section = *section;
        let kind = *kind;
        let type_str = match kind {
            FieldKind::Str => "string",
            FieldKind::Bool => "bool",
            FieldKind::Int => "integer",
            FieldKind::Float => "float",
            FieldKind::List => "list",
        };
        if section != last_section {
            if !last_section.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("**`[{section}]`**\n\n"));
            out.push_str("| Key | Type | Default | What it does |\n|---|---|---|---|\n");
            last_section = section;
        }
        let esc = |s: &str| s.replace('|', "\\|");
        out.push_str(&format!(
            "| `{key}` | {type_str} | {} | {} |\n",
            esc(default),
            esc(doc)
        ));
    }
    out
}

/// The legacy -> new mapping as markdown.
pub fn show_legacy_markdown() -> String {
    let mut out = String::new();
    out.push_str("| Legacy env var | New key | Still honored? |\n|---|---|---|\n");
    for name in LEGACY_VARS {
        let (section, key) = legacy_target_of(name);
        out.push_str(&format!(
            "| `{name}` | `{section}.{key}` | yes (deprecated; still supported in v4) |\n"
        ));
    }
    out
}

/// Best-effort mapping of a legacy var name to its config key (for
/// doctor output and `--legacy` docs; mirrors legacy_layer()).
pub(crate) fn legacy_target_of(name: &str) -> (&'static str, &'static str) {
    match name {
        "DONSETCH_TRANSPORT" => ("transport", "kind"),
        "DONSETCH_HTTP_HOST" => ("transport", "host"),
        "DONSETCH_HTTP_PORT" => ("transport", "port"),
        "DONSETCH_HTTP_TOKEN" => ("transport", "token"),
        "DONSETCH_HTTP_TIMEOUT_SECS" => ("transport", "timeout_secs"),
        "DONSETCH_HTTP_CORS" => ("transport", "cors"),
        "DONSETCH_MCP_TEXT_ONLY" => ("mcp", "text_only"),
        "DONSETCH_URL_HANDLES" => ("mcp", "url_handles"),
        "DONSEEK_NO_DISK_STATE" => ("state", "no_disk_state"),
        "DONSETCH_NO_ROUTE_MEMORY" => ("state", "route_memory"),
        "DONSETCH_ROUTE_MEMORY_READONLY" => ("state", "route_memory"),
        "DONSETCH_ALLOW_PRIVATE_EGRESS" => ("fetch", "allow_private_egress"),
        "DONSETCH_H3" => ("fetch", "h3"),
        "DONSETCH_NO_H3" => ("fetch", "h3"),
        "DONSETCH_NO_ALT_SVC" => ("fetch", "alt_svc"),
        "DONSETCH_SHADOW_FETCH" => ("fetch", "shadow_fetch"),
        "DONSETCH_NO_SHADOW_FETCH" => ("fetch", "shadow_fetch"),
        "DONSETCH_SHADOW_DEADLINE_MS" => ("fetch", "shadow_deadline_ms"),
        "DONSETCH_NO_ENV_PROXY" => ("proxy", "from_environment"),
        "DONSEEK_PROXIES" => ("proxy", "pool"),
        "DONSETCH_NO_EGRESS_PERSIST" => ("proxy", "egress_persist"),
        "DONSETCH_FETCH_ROTATE" => ("proxy", "fetch_rotate"),
        "DONSETCH_NO_FETCH_ROTATE" => ("proxy", "fetch_rotate"),
        "DONSETCH_NO_CRAWL_ROTATE" => ("proxy", "crawl_rotate"),
        "DONSETCH_NO_ADAPTERS" => ("fetch", "adapters"),
        "DONSETCH_ADAPTER_DUMP" => ("fetch", "adapter_dump_dir"),
        "DONSETCH_NO_CRAWL_SHAPE" => ("fetch", "crawl_shape"),
        "DONSETCH_NO_PREWARM" => ("fetch", "prewarm"),
        "DONSETCH_PDF_MAX_MB" => ("fetch", "pdf_max_mb"),
        "DONSHEET_OCR" => ("fetch", "ocr"),
        "DONSHEET_OCR_MAX_PAGES" => ("fetch", "ocr_max_pages"),
        "DONSETCH_UNLOCKER_ZONE" => ("bypass", "zone"),
        "DONSETCH_BYPASS_MAX_DAILY" => ("bypass", "max_daily"),
        "DONSETCH_BYPASS_TIMEOUT_SECS" => ("bypass", "timeout_secs"),
        "DONSETCH_BYPASS_RENDER" => ("bypass", "render"),
        "DONSETCH_BYPASS_ENDPOINT" => ("bypass", "endpoint"),
        "DONSETCH_BYPASS_CACHE" => ("bypass", "cache"),
        "DONSETCH_BYPASS_CACHE_TTL_SECS" => ("bypass", "cache_ttl_secs"),
        "DONSETCH_BYPASS_CACHE_MAX_ENTRIES" => ("bypass", "cache_max_entries"),
        "DONSETCH_GOOGLE_PROFILE" => ("search", "google_profile"),
        "DONSEEK_NO_TOPUP" => ("search", "rerank_topup"),
        "DONSEEK_RERANK_THREADS" => ("search", "rerank_threads"),
        "DONSETCH_BRIGHTDATA_ZONE" => ("search", "brightdata_zone"),
        "DONSETCH_NO_QUALITY_PRIOR" => ("search", "quality_prior"),
        "DONSETCH_OUTCOME_FEEDBACK" => ("search", "outcome_feedback"),
        "DONSETCH_NO_SEARCH_EARLY" => ("search", "search_early"),
        "DONSETCH_NO_QUERY_COMPILE" => ("search", "query_compile"),
        "DONSETCH_NO_SERP_INSTANT" => ("search", "serp_instant"),
        "DONSETCH_NO_MLDSA_SIGALGS" => ("tls", "mldsa_sigalgs"),
        "DONSETCH_NO_HOST_PACE_FILE" => ("fetch", "host_pace_file"),
        "DONSETCH_BYPASS" => ("bypass", "enabled"),
        "DONGHOST_CHROME" => ("browser", "chromium_path"),
        "DONSETCH_NO_ROUTE_PROBES" => ("browser", "route_probes"),
        "DONSETCH_PROBE_SCAN_SECS" => ("browser", "probe_scan_secs"),
        "DONSETCH_PROBE_STALE_SECS" => ("browser", "probe_stale_secs"),
        "DONSETCH_LOGIN_FORCE" => ("browser", "login_force"),
        "DONGHOST_DEBUG" => ("debug", "ghost"),
        "DONSEEK_DEBUG" => ("debug", "search"),
        "DONSHEET_DEBUG" => ("debug", "pdf"),
        "DONSHEET_DEBUG_MATRIX" => ("debug", "pdf_matrix"),
        "DONSHEET_DEBUG_CHARS" => ("debug", "pdf_chars"),
        "DONSHEET_DEBUG_WORDS" => ("debug", "pdf_words"),
        "DONSIFT_DEBUG" => ("debug", "extract"),
        "DONSETCH_DEBUG_ECHO" => ("debug", "echo_scorecard"),
        _ => ("", ""),
    }
}

// ---------------------------------------------------------------------------
// The global
// ---------------------------------------------------------------------------

static CONFIG: OnceLock<Loaded> = OnceLock::new();

fn install_loaded_inner(loaded: Loaded) -> Result<(), ConfigError> {
    validate(&loaded.config)?;
    // One warning for the search.rerank* keys, which are accepted no-ops for one
    // release: a user who set them must not silently believe a model is
    // running, and a config file from 5.2 must still load.
    if loaded.config.search.rerank
        || loaded.config.search.rerank_threads != 0
        || !loaded.config.search.rerank_topup
    {
        crate::diag!(
            "donsetch: search.rerank* is deprecated and has no effect: search runs no model (BM25+, RM3 and a compiled linear ranker instead)"
        );
    }
    CONFIG
        .set(loaded)
        .map_err(|_| ConfigError::Env("config is already installed in this process".into()))
}

/// Install a validated programmatic config. Errors are fatal and reported to
/// the caller.
/// Installing twice in one process is an error, not a silent no-op:
/// the first install is the contract the whole daemon reads.
pub fn install(cfg: DonsetchConfig) -> Result<(), ConfigError> {
    install_loaded_inner(Loaded {
        config: cfg,
        warnings: Vec::new(),
        file: None,
        merged: config::Map::new(),
    })
}

/// Install the exact layered snapshot returned by [`load`]. Keeping its
/// origins beside the typed config preserves source-sensitive compatibility
/// without re-reading legacy environment variables in runtime consumers.
pub fn install_loaded(loaded: Loaded) -> Result<(), ConfigError> {
    install_loaded_inner(loaded)
}

/// The process config, initializing lazily from defaults + env + file.
///
/// Errors at this path cannot be fatal (no caller context), so the error
/// and the default config are reported to stderr and the default is used;
/// the binary entry points call `load()` + `install_loaded()` first so real
/// users always get the loud path.
fn installed() -> &'static Loaded {
    CONFIG.get_or_init(|| match load() {
        Ok(loaded) => {
            for w in &loaded.warnings {
                crate::diag!("[donsetch config] {w}");
            }
            loaded
        }
        Err(e) => {
            crate::diag!("[donsetch config] {e}; using defaults");
            Loaded {
                config: DonsetchConfig::default(),
                warnings: Vec::new(),
                file: None,
                merged: config::Map::new(),
            }
        }
    })
}

pub fn cfg() -> &'static DonsetchConfig {
    &installed().config
}

/// The installed layer supplying the default MCP output mode.
pub(crate) fn mcp_text_only_source() -> &'static str {
    installed()
        .origin_of_path(&["mcp", "text_only"])
        .unwrap_or("default")
}

pub(crate) fn browser_string_is_supplied(path: &str, value: &str, legacy_name: &str) -> bool {
    installed().browser_string_is_supplied(path, value, legacy_name)
}

pub(crate) fn mirrored_os(
    path: &str,
    configured: &str,
    ambient_name: &str,
) -> Option<std::ffi::OsString> {
    installed().mirrored_os(path, configured, ambient_name)
}

// ---------------------------------------------------------------------------
// Shared parsers (kept for tests + non-config uses)
// ---------------------------------------------------------------------------

/// Strict opt-in flag parser: only `1`, `true`, `on` count.
pub(crate) fn env_flag_value(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_some_and(|value| {
            value.eq_ignore_ascii_case("1")
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("on")
        })
}

/// Write a file that holds credentials (API keys, proxy passwords)
/// so that it is owner-only from the moment it exists.
///
/// `fs::write` followed by `set_permissions` creates the file at the
/// umask default (0644 on most systems) and only tightens it after
/// the secret has already landed: a world-readable window, and a
/// world-readable file for good if anything fails in between. This
/// opens with mode 0600 up front, then also re-applies 0600 for the
/// case where the file already existed with looser permissions
/// (`mode` on open only affects creation). Non-Unix: plain write.
pub(crate) fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::fs::PermissionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.flush()
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)
    }
}

/// Atomically write an owner-only file using a per-process, per-write unique
/// temp path so concurrent MCP + CLI processes never clobber each other's
/// `.tmp` file mid-rename. Cleans up the temp file on any write/rename error.
pub(crate) fn write_private_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{seq}.tmp", std::process::id()));
    if let Err(err) = write_private(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_env(name: &str, value: impl AsRef<std::ffi::OsStr>) {
        unsafe { std::env::set_var(name, value) }
    }

    fn unset_env(name: &str) {
        unsafe { std::env::remove_var(name) }
    }

    /// Snapshot-and-clear every donsetch env var (process-per-test makes
    /// this safe; the guard restores the shell on drop so the dev's own
    /// exports never leak into a sibling test process image).
    struct EnvGuard {
        saved: Vec<(String, Option<std::ffi::OsString>)>,
    }

    fn clean_env() -> EnvGuard {
        let mut saved = Vec::new();
        let prefixes = [
            "DONSETCH_",
            "DONSEEK_",
            "DONSHEET_",
            "DONGHOST_",
            "DONSIFT_",
            "CLOAKBROWSER_",
        ];
        // Snapshot first: mutating the env while iterating vars_os
        // deadlocks on the env lock.
        let snapshot: Vec<(String, std::ffi::OsString)> = std::env::vars_os()
            .filter_map(|(k, v)| {
                let name = k.to_str()?.to_string();
                prefixes
                    .iter()
                    .any(|p| name.starts_with(p))
                    .then_some((name, v))
            })
            .collect();
        for (name, v) in snapshot {
            unset_env(&name);
            saved.push((name, Some(v)));
        }
        EnvGuard { saved }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.saved {
                match value {
                    Some(v) => set_env(name, v),
                    None => unset_env(name),
                }
            }
        }
    }

    // #305: the default location is the developer's real config. A
    // test that sets no `DONSETCH_CONFIG` must not read it, even when
    // a file sits there (planted under a private XDG_CONFIG_HOME here,
    // which `dirs::config_dir()` honours on Linux, so there the first
    // half is a red-on-old check; Windows and macOS ignore XDG, so on
    // a clean box the test asserts the short-circuit itself, while a
    // box that has a real `%APPDATA%\donsetch\donsetch.toml` still
    // gets the red-on-old check).
    #[test]
    fn the_default_config_location_is_not_read_under_test() {
        let _guard = clean_env();
        let home = std::env::temp_dir().join(format!(
            "donsetch-cfg-home-{}-{}",
            std::process::id(),
            rand_suffix()
        ));
        let dir = home.join("donsetch");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("donsetch.toml"), "[state]\nno_disk_state = true\n").unwrap();
        let saved_xdg = std::env::var_os("XDG_CONFIG_HOME");
        set_env("XDG_CONFIG_HOME", &home);
        let found = toml_path();
        match saved_xdg {
            Some(v) => set_env("XDG_CONFIG_HOME", v),
            None => unset_env("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(
            found, None,
            "the planted default-location file was picked up"
        );
        // An explicit path is still honoured.
        let tmp = std::env::temp_dir();
        let path = write_cfg(&tmp, "[state]\nno_disk_state = true\n");
        set_env("DONSETCH_CONFIG", &path);
        assert_eq!(toml_path().as_deref(), Some(path.as_path()));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    // `DONSETCH_NO_CONFIG_FILE` is the one opt-out flag in the loader:
    // it used to skip the file for any value that was not an off-word,
    // an empty export included (`VAR= cmd`, a `[env]` block with a
    // blank value), which silently dropped the developer's config and,
    // with `DONSETCH_CONFIG` also set, failed the load naming a `=1`
    // the user never wrote. It reads like every other boolean now.
    #[test]
    fn no_config_file_takes_only_a_true_word() {
        let _guard = clean_env();
        let tmp = std::env::temp_dir();
        let path = write_cfg(&tmp, "[state]\nno_disk_state = true\n");
        set_env("DONSETCH_CONFIG", &path);
        for keeps in ["", "  ", "0", "false", "off", "no", "n", "N", "maybe"] {
            set_env("DONSETCH_NO_CONFIG_FILE", keeps);
            let loaded = load().unwrap_or_else(|e| panic!("{keeps:?} must keep the file: {e}"));
            assert_eq!(loaded.file.as_deref(), Some(path.as_path()), "{keeps:?}");
            assert!(
                loaded.config.state.no_disk_state,
                "{keeps:?}: the file was read"
            );
        }
        // A value that is not a boolean is said so, once.
        set_env("DONSETCH_NO_CONFIG_FILE", "maybe");
        let loaded = load().unwrap();
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("DONSETCH_NO_CONFIG_FILE") && w.contains("maybe")),
            "{:?}",
            loaded.warnings
        );
        // A true word skips the file, and with DONSETCH_CONFIG set that
        // is the documented hard error.
        for skips in ["1", "true", "on", "yes", "Y"] {
            set_env("DONSETCH_NO_CONFIG_FILE", skips);
            assert!(
                load().is_err(),
                "{skips:?} with DONSETCH_CONFIG must be refused"
            );
        }
        unset_env("DONSETCH_CONFIG");
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        assert_eq!(load().unwrap().file, None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn write_cfg(tmp: &std::path::Path, text: &str) -> std::path::PathBuf {
        let dir = tmp.join(format!("cfg-{}-{}", std::process::id(), rand_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("donsetch.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn rand_suffix() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_string()
    }

    /// Presence beats default-equality: a top layer that sets a field to
    /// its own default is still a setting and must win (the old value-
    /// difference fold dropped it and lied about the origin).
    #[test]
    fn layer_fold_is_by_presence_not_value() {
        let guard = clean_env();
        let path = write_cfg(&std::env::temp_dir(), "[fetch]\nprewarm = false\n");
        set_env("DONSETCH_CONFIG", &path);
        set_env("DONSETCH_FETCH__PREWARM", "true");
        let loaded = load().expect("load");
        assert!(
            loaded.config.fetch.prewarm,
            "env set it true explicitly; presence must beat default-equality"
        );
        let rows = origins(&loaded.merged, &loaded.config);
        let origin = rows
            .iter()
            .find(|(s, k, _, _)| *s == "fetch" && *k == "prewarm")
            .expect("prewarm row")
            .3
            .clone();
        assert_eq!(origin, "DONSETCH_FETCH__PREWARM");
        drop(guard);
    }

    #[test]
    fn invalid_file_value_is_not_hidden_by_valid_env_override() {
        let guard = clean_env();
        let path = write_cfg(&std::env::temp_dir(), "[transport]\nport = 0\n");
        set_env("DONSETCH_CONFIG", &path);
        set_env("DONSETCH_TRANSPORT__PORT", "4321");

        let err = match load() {
            Err(err) => err,
            Ok(_) => panic!("the invalid file layer must fail before the env override"),
        };
        match err {
            ConfigError::File {
                path: reported,
                message,
            } => {
                assert_eq!(reported, path.display().to_string());
                assert!(
                    message.contains("transport.port = 0"),
                    "wrong file error: {message}"
                );
            }
            other => panic!("the error must be attributed to the file, got {other}"),
        }
        drop(guard);
    }

    #[test]
    fn valid_file_value_is_overridden_by_new_env_with_env_origin() {
        let guard = clean_env();
        let path = write_cfg(&std::env::temp_dir(), "[transport]\nport = 1234\n");
        set_env("DONSETCH_CONFIG", &path);
        set_env("DONSETCH_TRANSPORT__PORT", "4321");

        let loaded = load().expect("both modern sources are valid");
        assert_eq!(loaded.config.transport.port, 4321);
        let origin = origins(&loaded.merged, &loaded.config)
            .into_iter()
            .find(|(section, key, _, _)| *section == "transport" && *key == "port")
            .expect("transport.port row")
            .3;
        assert_eq!(origin, "DONSETCH_TRANSPORT__PORT");
        drop(guard);
    }

    /// The documented order is defaults < legacy < file < new env; the
    /// implementation folded legacy AFTER the file, so a legacy value
    /// beat the TOML. Pinned now.
    #[test]
    fn legacy_layer_loses_to_the_file() {
        let guard = clean_env();
        let path = write_cfg(&std::env::temp_dir(), "[fetch]\npdf_max_mb = 44\n");
        set_env("DONSETCH_CONFIG", &path);
        set_env("DONSETCH_PDF_MAX_MB", "7");
        let loaded = load().expect("load");
        assert_eq!(
            loaded.config.fetch.pdf_max_mb, 44,
            "the file layer must beat the legacy env name"
        );
        drop(guard);
    }

    #[test]
    fn browser_strings_distinguish_legacy_presence_modern_reset_and_ambient_fallback() {
        let guard = clean_env();
        let playwright = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH");
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        set_env("PLAYWRIGHT_BROWSERS_PATH", "/ambient/playwright");

        let fields = [(
            "browser.chromium_path",
            "DONGHOST_CHROME",
            "DONSETCH_BROWSER__CHROMIUM_PATH",
        )];

        let absent = load().expect("absent browser overrides");
        for (path, legacy, _) in fields {
            assert!(!absent.browser_string_is_supplied(path, "", legacy));
        }
        assert_eq!(
            absent.mirrored_os("browser.playwright_path", "", "PLAYWRIGHT_BROWSERS_PATH"),
            Some("/ambient/playwright".into()),
            "an absent config mirror must use the ambient OS value"
        );

        for (_, legacy, _) in fields {
            set_env(legacy, "");
        }
        let legacy_empty = load().expect("empty legacy browser overrides");
        for (path, legacy, _) in fields {
            assert!(
                legacy_empty.browser_string_is_supplied(path, "", legacy),
                "{legacy}=empty was historically present"
            );
        }

        for (_, _, modern) in fields {
            set_env(modern, "");
        }
        set_env("DONSETCH_BROWSER__PLAYWRIGHT_PATH", "");
        let reset = load().expect("modern empty reset");
        for (path, legacy, _) in fields {
            assert!(
                !reset.browser_string_is_supplied(path, "", legacy),
                "a modern empty {path} must clear the lower legacy override"
            );
        }
        assert_eq!(
            reset.mirrored_os("browser.playwright_path", "", "PLAYWRIGHT_BROWSERS_PATH"),
            Some(std::ffi::OsString::new()),
            "an explicit empty mirror must reset, not revive, the ambient value"
        );

        match playwright {
            Some(value) => set_env("PLAYWRIGHT_BROWSERS_PATH", value),
            None => unset_env("PLAYWRIGHT_BROWSERS_PATH"),
        }
        drop(guard);
    }

    #[test]
    fn legacy_route_memory_flags_compose_with_kill_switch_precedence() {
        struct Case {
            no_route_memory: Option<&'static str>,
            readonly: Option<&'static str>,
            modern: Option<&'static str>,
            expected: RouteMemory,
            origin: &'static str,
        }

        let cases = [
            Case {
                no_route_memory: None,
                readonly: None,
                modern: None,
                expected: RouteMemory::ReadWrite,
                origin: "default",
            },
            Case {
                no_route_memory: Some("1"),
                readonly: None,
                modern: None,
                expected: RouteMemory::Off,
                origin: "DONSETCH_NO_ROUTE_MEMORY",
            },
            Case {
                no_route_memory: None,
                readonly: Some("true"),
                modern: None,
                expected: RouteMemory::ReadOnly,
                origin: "DONSETCH_ROUTE_MEMORY_READONLY",
            },
            Case {
                no_route_memory: Some("1"),
                readonly: Some("1"),
                modern: None,
                expected: RouteMemory::Off,
                origin: "DONSETCH_NO_ROUTE_MEMORY",
            },
            Case {
                no_route_memory: Some("0"),
                readonly: Some("on"),
                modern: None,
                expected: RouteMemory::ReadOnly,
                origin: "DONSETCH_ROUTE_MEMORY_READONLY",
            },
            Case {
                no_route_memory: Some("1"),
                readonly: Some("1"),
                modern: Some("readwrite"),
                expected: RouteMemory::ReadWrite,
                origin: "DONSETCH_STATE__ROUTE_MEMORY",
            },
        ];

        for case in cases {
            let guard = clean_env();
            set_env("DONSETCH_NO_CONFIG_FILE", "1");
            if let Some(value) = case.no_route_memory {
                set_env("DONSETCH_NO_ROUTE_MEMORY", value);
            }
            if let Some(value) = case.readonly {
                set_env("DONSETCH_ROUTE_MEMORY_READONLY", value);
            }
            if let Some(value) = case.modern {
                set_env("DONSETCH_STATE__ROUTE_MEMORY", value);
            }

            let loaded = load().expect("route-memory combination must load");
            assert_eq!(loaded.config.state.route_memory, case.expected);
            let origin = origins(&loaded.merged, &loaded.config)
                .into_iter()
                .find(|(section, key, _, _)| *section == "state" && *key == "route_memory")
                .expect("route-memory origin")
                .3;
            assert_eq!(origin, case.origin);
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            drop(guard);
        }
    }

    #[test]
    fn legacy_bypass_cache_and_ttl_compose_in_historical_order() {
        struct Case {
            cache: Option<&'static str>,
            ttl: Option<&'static str>,
            modern_cache: Option<&'static str>,
            expected_cache: bool,
            expected_ttl: u64,
            cache_origin: &'static str,
            ttl_origin: &'static str,
            warning: Option<&'static str>,
        }

        let cases = [
            Case {
                cache: Some("0"),
                ttl: None,
                modern_cache: None,
                expected_cache: false,
                expected_ttl: 21_600,
                cache_origin: "DONSETCH_BYPASS_CACHE",
                ttl_origin: "default",
                warning: None,
            },
            Case {
                cache: Some("0"),
                ttl: Some("60"),
                modern_cache: None,
                expected_cache: true,
                expected_ttl: 60,
                cache_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                ttl_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                warning: None,
            },
            Case {
                cache: Some("0"),
                ttl: Some("not-a-number"),
                modern_cache: None,
                expected_cache: false,
                expected_ttl: 21_600,
                cache_origin: "DONSETCH_BYPASS_CACHE",
                ttl_origin: "default",
                warning: Some("DONSETCH_BYPASS_CACHE_TTL_SECS: not a number"),
            },
            Case {
                cache: Some("0"),
                ttl: Some("0"),
                modern_cache: None,
                expected_cache: false,
                expected_ttl: 21_600,
                cache_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                ttl_origin: "default",
                warning: None,
            },
            Case {
                cache: None,
                ttl: Some("60"),
                modern_cache: None,
                expected_cache: true,
                expected_ttl: 60,
                cache_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                ttl_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                warning: None,
            },
            Case {
                cache: None,
                ttl: Some("0"),
                modern_cache: None,
                expected_cache: false,
                expected_ttl: 21_600,
                cache_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                ttl_origin: "default",
                warning: None,
            },
            Case {
                cache: Some("0"),
                ttl: Some("86401"),
                modern_cache: None,
                expected_cache: false,
                expected_ttl: 21_600,
                cache_origin: "DONSETCH_BYPASS_CACHE",
                ttl_origin: "default",
                warning: Some("DONSETCH_BYPASS_CACHE_TTL_SECS=86401: out of range 0..=86400"),
            },
            Case {
                cache: Some("0"),
                ttl: Some("60"),
                modern_cache: Some("false"),
                expected_cache: false,
                expected_ttl: 60,
                cache_origin: "DONSETCH_BYPASS__CACHE",
                ttl_origin: "DONSETCH_BYPASS_CACHE_TTL_SECS",
                warning: None,
            },
            Case {
                cache: None,
                ttl: Some("0"),
                modern_cache: Some("true"),
                expected_cache: true,
                expected_ttl: 21_600,
                cache_origin: "DONSETCH_BYPASS__CACHE",
                ttl_origin: "default",
                warning: None,
            },
        ];

        for case in cases {
            let guard = clean_env();
            set_env("DONSETCH_NO_CONFIG_FILE", "1");
            if let Some(value) = case.cache {
                set_env("DONSETCH_BYPASS_CACHE", value);
            }
            if let Some(value) = case.ttl {
                set_env("DONSETCH_BYPASS_CACHE_TTL_SECS", value);
            }
            if let Some(value) = case.modern_cache {
                set_env("DONSETCH_BYPASS__CACHE", value);
            }

            let loaded = load().expect("bypass-cache combination must load");
            assert_eq!(loaded.config.bypass.cache, case.expected_cache);
            assert_eq!(loaded.config.bypass.cache_ttl_secs, case.expected_ttl);
            let rows = origins(&loaded.merged, &loaded.config);
            let cache_origin = rows
                .iter()
                .find(|(section, key, _, _)| *section == "bypass" && *key == "cache")
                .expect("cache origin")
                .3
                .as_str();
            let ttl_origin = rows
                .iter()
                .find(|(section, key, _, _)| *section == "bypass" && *key == "cache_ttl_secs")
                .expect("TTL origin")
                .3
                .as_str();
            assert_eq!(cache_origin, case.cache_origin);
            assert_eq!(ttl_origin, case.ttl_origin);
            match case.warning {
                Some(expected) => assert_eq!(loaded.warnings, [format!("ignoring {expected}")]),
                None => assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings),
            }
            drop(guard);
        }
    }

    /// Legacy names keep their historical soft semantics: a value
    /// outside the sane range warns and keeps the default, never a hard
    /// failure (review finding: both caps used to exit 1).
    #[test]
    fn legacy_out_of_range_warns_and_keeps_the_default() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        set_env("DONSETCH_PDF_MAX_MB", "-1");
        set_env("DONSETCH_HTTP_PORT", "99999");
        let loaded = load().expect("legacy values must never fail hard");
        assert_eq!(loaded.config.fetch.pdf_max_mb, 100);
        assert_eq!(loaded.config.transport.port, 8765);
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("DONSETCH_HTTP_PORT=99999"))
        );
        assert!(
            loaded
                .warnings
                .iter()
                .any(|w| w.contains("DONSETCH_PDF_MAX_MB=-1"))
        );
        drop(guard);
    }

    /// proxy.from_environment gates the AMBIENT proxy convention, not
    /// the config-file slots: an explicit TOML proxy must survive the
    /// kill switch (the old caller-side gate starved it).
    ///
    /// Isolation note: relies on nextest's process-per-test runner
    /// (env mutation + the process-wide cfg() OnceLock: the first
    /// cfg() call freezes the config layer, so keep this out of
    /// shared-process runners).
    #[test]
    fn from_environment_off_keeps_toml_proxy_slots_alive() {
        let guard = clean_env();
        let path = write_cfg(
            &std::env::temp_dir(),
            "[proxy]\nhttp = \"http://unlocker.local:3128\"\nfrom_environment = false\n",
        );
        set_env("DONSETCH_CONFIG", &path);
        let loaded = load().expect("load");
        assert!(!loaded.config.proxy.from_environment);
        assert_eq!(loaded.config.proxy.http, "http://unlocker.local:3128");
        // The resolver must see the slot even with the ambient gate off.
        let picked = crate::egress::proxy::from_env_for("http://example.com").unwrap();
        assert!(
            picked.is_some(),
            "an explicit TOML proxy must survive from_environment=false"
        );
        drop(guard);
    }

    /// A file that merely exists is not a setter for every key: only the
    /// keys present in it carry the file origin (the old code stamped
    /// 72/74 rows as file:).
    #[test]
    fn file_origin_reports_only_present_keys() {
        let guard = clean_env();
        let path = write_cfg(&std::env::temp_dir(), "[fetch]\nh3 = true\n");
        set_env("DONSETCH_CONFIG", &path);
        let loaded = load().expect("load");
        let rows = origins(&loaded.merged, &loaded.config);
        let file_rows: Vec<&(_, _, _, _)> =
            rows.iter().filter(|r| r.3.starts_with("file:")).collect();
        assert_eq!(file_rows.len(), 1, "exactly one key came from the file");
        assert_eq!(file_rows[0].0, "fetch");
        assert_eq!(file_rows[0].1, "h3");
        let defaulted = rows.iter().filter(|r| !r.3.starts_with("file:")).count();
        assert!(defaulted >= 70, "everything else stays default-origin");
        drop(guard);
    }

    /// Falsy spellings of DONSETCH_NO_CONFIG_FILE mean "the file layer
    /// is on": only truthy values disable it.
    #[test]
    fn no_config_file_falsy_words_still_load_the_file() {
        for falsy in ["0", "false", "off", "no"] {
            let guard = clean_env();
            let path = write_cfg(&std::env::temp_dir(), "[fetch]\nh3 = true\n");
            set_env("DONSETCH_CONFIG", &path);
            set_env("DONSETCH_NO_CONFIG_FILE", falsy);
            let loaded = load().expect("load");
            assert!(
                loaded.config.fetch.h3,
                "DONSETCH_NO_CONFIG_FILE={falsy} must not disable the file layer"
            );
            drop(guard);
        }
    }

    #[test]
    fn modern_http_tokens_are_strict_and_errors_never_echo_them() {
        let guard = clean_env();
        let file_secret = "file token sentinel";
        let path = write_cfg(
            &std::env::temp_dir(),
            &format!("[transport]\ntoken = {file_secret:?}\n"),
        );
        set_env("DONSETCH_CONFIG", &path);
        let error = load()
            .err()
            .expect("whitespace token must fail")
            .to_string();
        assert!(error.contains("transport.token"), "{error}");
        assert!(!error.contains(file_secret), "file token leaked: {error}");

        unset_env("DONSETCH_CONFIG");
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let env_secret = "environment token sentinel";
        set_env("DONSETCH_TRANSPORT__TOKEN", env_secret);
        let error = load()
            .err()
            .expect("whitespace token must fail")
            .to_string();
        assert!(error.contains("DONSETCH_TRANSPORT__TOKEN"), "{error}");
        assert!(!error.contains(env_secret), "env token leaked: {error}");

        set_env("DONSETCH_TRANSPORT__TOKEN", "   ");
        assert!(
            load().is_err(),
            "whitespace-only token must not disable auth"
        );

        set_env("DONSETCH_TRANSPORT__TOKEN", "Abc-._~+/=:");
        let loaded = load().expect("visible ASCII token");
        assert_eq!(loaded.config.transport.token, "Abc-._~+/=:");

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;

            set_env(
                "DONSETCH_TRANSPORT__TOKEN",
                std::ffi::OsString::from_vec(b"modern-\xff-token".to_vec()),
            );
            let error = load().err().expect("non-UTF-8 token must fail").to_string();
            assert!(error.contains("DONSETCH_TRANSPORT__TOKEN"), "{error}");
            assert!(error.contains("visible ASCII"), "{error}");
        }
        drop(guard);
    }

    #[test]
    fn legacy_http_token_value_survives_and_modern_empty_can_disable_auth() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        set_env("DONSETCH_HTTP_TOKEN", " padded legacy token ");
        let loaded = load().expect("legacy token");
        assert_eq!(
            configured_http_token(&loaded.config.transport.token),
            Some(" padded legacy token ")
        );

        set_env("DONSETCH_TRANSPORT__TOKEN", "");
        let loaded = load().expect("modern empty override");
        assert_eq!(loaded.config.transport.token, "");
        assert_eq!(configured_http_token(&loaded.config.transport.token), None);

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;

            unset_env("DONSETCH_TRANSPORT__TOKEN");
            set_env(
                "DONSETCH_HTTP_TOKEN",
                std::ffi::OsString::from_vec(b"legacy-\xff-token".to_vec()),
            );
            let error = load()
                .err()
                .expect("invalid token must stop startup")
                .to_string();
            assert!(
                error.contains("DONSETCH_HTTP_TOKEN: not valid UTF-8"),
                "{error}"
            );
            assert!(!error.contains("legacy-"));
        }
        drop(guard);
    }

    #[test]
    fn fetch_rotate_defaults_off_and_opts_in() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            !loaded.config.proxy.fetch_rotate,
            "proxy.fetch_rotate must default false: fetch rides the home IP unless opted in"
        );
        set_env("DONSETCH_FETCH_ROTATE", "1");
        let loaded = load().expect("opt-in");
        assert!(
            loaded.config.proxy.fetch_rotate,
            "DONSETCH_FETCH_ROTATE must map to proxy.fetch_rotate=true"
        );
        set_env("DONSETCH_NO_FETCH_ROTATE", "1");
        let loaded = load().expect("kill switch");
        assert!(
            !loaded.config.proxy.fetch_rotate,
            "DONSETCH_NO_FETCH_ROTATE must force proxy.fetch_rotate=false over the opt-in"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_FETCH_ROTATE"),
            ("proxy", "fetch_rotate")
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_FETCH_ROTATE"),
            ("proxy", "fetch_rotate")
        );
        drop(guard);
    }

    #[test]
    fn crawl_rotate_defaults_on_and_honors_opt_out() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            loaded.config.proxy.crawl_rotate,
            "proxy.crawl_rotate must default true: crawl is a pool consumer"
        );
        set_env("DONSETCH_NO_CRAWL_ROTATE", "1");
        let loaded = load().expect("opt-out");
        assert!(
            !loaded.config.proxy.crawl_rotate,
            "DONSETCH_NO_CRAWL_ROTATE must map to proxy.crawl_rotate=false"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_CRAWL_ROTATE"),
            ("proxy", "crawl_rotate")
        );
        drop(guard);
    }

    #[test]
    fn set_toml_bool_edits_in_place_and_preserves_the_rest() {
        let text = "# keep me\n[proxy]\nfrom_environment = true\nfetch_rotate = true # old\n\n[fetch]\nh3 = false\n";
        let out = super::set_toml_bool(text, "proxy", "fetch_rotate", false);
        assert!(out.contains("# keep me"));
        assert!(out.contains("fetch_rotate = false"));
        assert!(!out.contains("fetch_rotate = true"));
        assert!(out.contains("[fetch]\nh3 = false"));

        // Key absent from an existing section: inserted under the header.
        let out = super::set_toml_bool(text, "proxy", "crawl_rotate", false);
        assert!(
            out.contains("[proxy]\ncrawl_rotate = false"),
            "missing key must land right under its section header: {out}"
        );

        // Section absent: appended; a second identical call is a no-op.
        let out = super::set_toml_bool("[fetch]\nh3 = false\n", "proxy", "crawl_rotate", true);
        assert!(out.contains("[proxy]\ncrawl_rotate = true"));
        let twice = super::set_toml_bool(&out, "proxy", "crawl_rotate", true);
        assert_eq!(out, twice, "a second identical call must not duplicate");

        // A longer key that merely starts with the name is untouched.
        let out = super::set_toml_bool(
            "[proxy]\nfetch_rotate_extra = 1\n",
            "proxy",
            "fetch_rotate",
            false,
        );
        assert!(out.contains("fetch_rotate_extra = 1"));
        assert!(out.contains("fetch_rotate = false"));
    }

    #[test]
    fn set_file_bool_round_trips_through_the_loader() {
        let guard = clean_env();
        let dir =
            std::env::temp_dir().join(format!("cfg-set-{}-{}", std::process::id(), rand_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("donsetch.toml");
        set_env("DONSETCH_CONFIG", &path);
        let written = super::set_file_bool("proxy", "fetch_rotate", true).expect("write on");
        assert_eq!(written, path);
        assert!(load().expect("load on").config.proxy.fetch_rotate);
        super::set_file_bool("proxy", "fetch_rotate", false).expect("write off");
        assert!(!load().expect("load off").config.proxy.fetch_rotate);
        super::set_file_bool("proxy", "crawl_rotate", false).expect("write crawl off");
        let loaded = load().expect("load crawl off");
        assert!(!loaded.config.proxy.crawl_rotate);
        assert!(loaded.file.is_some(), "the written file is the file layer");
        let _ = std::fs::remove_dir_all(&dir);
        drop(guard);
    }

    #[test]
    fn quality_prior_defaults_on_and_honors_kill_switch() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            loaded.config.search.quality_prior,
            "search.quality_prior must default true"
        );
        set_env("DONSETCH_NO_QUALITY_PRIOR", "1");
        let loaded = load().expect("kill switch");
        assert!(
            !loaded.config.search.quality_prior,
            "DONSETCH_NO_QUALITY_PRIOR must map to search.quality_prior=false"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_QUALITY_PRIOR"),
            ("search", "quality_prior")
        );
        drop(guard);
    }

    #[test]
    fn outcome_feedback_defaults_off_and_env_enables() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            !loaded.config.search.outcome_feedback,
            "search.outcome_feedback must default false (soak gate)"
        );
        set_env("DONSETCH_OUTCOME_FEEDBACK", "1");
        let loaded = load().expect("enable");
        assert!(
            loaded.config.search.outcome_feedback,
            "DONSETCH_OUTCOME_FEEDBACK must map to search.outcome_feedback=true"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_OUTCOME_FEEDBACK"),
            ("search", "outcome_feedback")
        );
        drop(guard);
    }

    #[test]
    fn search_early_defaults_on_and_honors_kill_switch() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            loaded.config.search.search_early,
            "search.search_early must default true"
        );
        set_env("DONSETCH_NO_SEARCH_EARLY", "1");
        let loaded = load().expect("kill switch");
        assert!(
            !loaded.config.search.search_early,
            "DONSETCH_NO_SEARCH_EARLY must map to search.search_early=false"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_SEARCH_EARLY"),
            ("search", "search_early")
        );
        drop(guard);
    }

    #[test]
    fn query_compile_defaults_on_and_honors_kill_switch() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            loaded.config.search.query_compile,
            "search.query_compile must default true"
        );
        set_env("DONSETCH_NO_QUERY_COMPILE", "1");
        let loaded = load().expect("kill switch");
        assert!(
            !loaded.config.search.query_compile,
            "DONSETCH_NO_QUERY_COMPILE must map to search.query_compile=false"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_QUERY_COMPILE"),
            ("search", "query_compile")
        );
        drop(guard);
    }

    #[test]
    fn serp_instant_defaults_off_and_can_be_turned_on() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            !loaded.config.search.serp_instant,
            "the instant block is page content: search returns the URL and a snippet"
        );
        // Enabling it is a config-file decision ([search] serp_instant = true),
        // not a default.
        assert_eq!(
            legacy_target_of("DONSETCH_NO_SERP_INSTANT"),
            ("search", "serp_instant")
        );
        drop(guard);
    }

    #[test]
    fn mldsa_sigalgs_defaults_on_and_honors_kill_switch() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            loaded.config.tls.mldsa_sigalgs,
            "tls.mldsa_sigalgs must default true (Chrome 151 parity)"
        );
        set_env("DONSETCH_NO_MLDSA_SIGALGS", "1");
        let loaded = load().expect("kill switch");
        assert!(
            !loaded.config.tls.mldsa_sigalgs,
            "DONSETCH_NO_MLDSA_SIGALGS must map to tls.mldsa_sigalgs=false"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_MLDSA_SIGALGS"),
            ("tls", "mldsa_sigalgs")
        );
        drop(guard);
    }

    #[test]
    fn host_pace_file_defaults_on_and_honors_kill_switch() {
        let guard = clean_env();
        set_env("DONSETCH_NO_CONFIG_FILE", "1");
        let loaded = load().expect("defaults");
        assert!(
            loaded.config.fetch.host_pace_file,
            "fetch.host_pace_file must default true"
        );
        set_env("DONSETCH_NO_HOST_PACE_FILE", "1");
        let loaded = load().expect("kill switch");
        assert!(
            !loaded.config.fetch.host_pace_file,
            "DONSETCH_NO_HOST_PACE_FILE must map to fetch.host_pace_file=false"
        );
        assert_eq!(
            legacy_target_of("DONSETCH_NO_HOST_PACE_FILE"),
            ("fetch", "host_pace_file")
        );
        drop(guard);
    }

    /// Each section must be a complete Markdown table: a section label,
    /// then a contiguous header, delimiter, and exactly one row per knob.
    /// Raw pipes in cells stay escaped so they cannot split a row.
    #[test]
    fn show_markdown_renders_one_complete_table_per_section() {
        let md = super::show_markdown();
        let blocks: Vec<&str> = md.trim().split("\n\n").collect();
        let mut sections: Vec<(&str, Vec<&str>)> = Vec::new();
        for (section, key, _, _, _) in fieldbook() {
            if sections.last().map(|(name, _)| *name) != Some(*section) {
                sections.push((*section, Vec::new()));
            }
            sections.last_mut().unwrap().1.push(*key);
        }

        assert_eq!(
            blocks.len(),
            sections.len() * 2,
            "each section must render as one label block and one table block"
        );
        let (block_pairs, remainder) = blocks.as_slice().as_chunks::<2>();
        assert!(remainder.is_empty());

        let mut row_count = 0;
        for ((section, keys), pair) in sections.iter().zip(block_pairs) {
            assert_eq!(pair[0], format!("**`[{section}]`**"));

            let lines: Vec<&str> = pair[1].lines().collect();
            assert_eq!(
                lines.first().copied(),
                Some("| Key | Type | Default | What it does |")
            );
            assert_eq!(
                lines.get(1).copied(),
                Some("|---|---|---|---|"),
                "section {section} has no Markdown table delimiter"
            );
            assert_eq!(
                lines.len() - 2,
                keys.len(),
                "section {section} does not have one row per knob"
            );

            for (row, key) in lines[2..].iter().zip(keys) {
                assert!(
                    row.starts_with(&format!("| `{key}` | ")),
                    "section {section} lost or reordered knob {key}: {row}"
                );
                assert_eq!(
                    row.matches(" | ").count(),
                    3,
                    "row split by an unescaped pipe: {row}"
                );
                row_count += 1;
            }
        }
        assert_eq!(row_count, fieldbook().len());

        // The transport.kind description does contain a pipe; the escape
        // must have fired on it.
        let kind_row = md
            .lines()
            .find(|l| l.contains("`kind`"))
            .expect("transport.kind not in the table");
        assert!(kind_row.contains("\\|"), "kind row lost its escaped pipe");
    }

    #[test]
    fn show_text_redacts_transport_and_proxy_secrets() {
        let mut c = DonsetchConfig::default();
        c.transport.token = "transport-secret-sentinel".into();
        c.proxy.http = "http://plain.proxy.example:8080".into();
        c.proxy.https = "http://alice:pa@ss@gw.example:2334".into();
        c.proxy.all = "socks5://bob:hunter2@other.example:1080".into();
        c.proxy.pool = vec![
            "http://carol:p@ss@a.example:8080".into(),
            "bare-user:bare-secret@b.example:8080".into(),
        ];
        c.proxy.no_proxy = "localhost,.internal.test".into();
        let loaded = Loaded {
            config: c,
            merged: config::Map::new(),
            warnings: Vec::new(),
            file: None,
        };
        let text = super::show_text(&loaded);
        for leak in [
            "transport-secret-sentinel",
            "pa@ss",
            "hunter2",
            "p@ss",
            "bare-user",
            "bare-secret",
        ] {
            assert!(!text.contains(leak), "config show leaked {leak:?}");
        }
        for masked in [
            "token              = \"***\"",
            "http://plain.proxy.example:8080",
            "http://***@gw.example:2334",
            "socks5://***@other.example:1080",
            "http://***@a.example:8080",
            "localhost,.internal.test",
            "[\"http://***@a.example:8080\", \"***\"]",
        ] {
            assert!(text.contains(masked), "missing masked form {masked:?}");
        }
    }

    #[test]
    fn show_text_preserves_empty_secret_fields_as_unset() {
        let config = DonsetchConfig::default();
        for (section, key) in [
            ("transport", "token"),
            ("proxy", "http"),
            ("proxy", "https"),
            ("proxy", "all"),
        ] {
            let shown = value_of(&config, section, key);
            assert_eq!(masked_value(&config, section, key, shown), "\"\"");
        }
        let shown = value_of(&config, "proxy", "pool");
        assert_eq!(masked_value(&config, "proxy", "pool", shown), "[]");
    }

    #[test]
    fn opt_in_flags_accept_only_explicit_true_values() {
        for value in ["1", "true", "TRUE", "on", "ON", " true ", "\t1\n"] {
            assert!(
                env_flag_value(Some(std::ffi::OsStr::new(value))),
                "{value:?}"
            );
        }

        for value in [
            "",
            "0",
            "false",
            "FALSE",
            "off",
            "OFF",
            "yes",
            "no",
            "enabled",
            "anything",
            " true-ish ",
        ] {
            assert!(
                !env_flag_value(Some(std::ffi::OsStr::new(value))),
                "{value:?}"
            );
        }

        assert!(!env_flag_value(None));
    }

    #[cfg(unix)]
    #[test]
    fn opt_in_flags_reject_non_unicode_values() {
        use std::os::unix::ffi::OsStrExt;

        assert!(!env_flag_value(Some(std::ffi::OsStr::from_bytes(
            b"true\xff"
        ))));
    }

    #[test]
    fn boolish_covers_both_truth_and_falsity_vocabularies() {
        for on in ["1", "true", "TRUE", "On", "YES", "y"] {
            assert_eq!(boolish(on), Some(true), "{on:?}");
        }
        for off in ["0", "false", "OFF", "No", "n"] {
            assert_eq!(boolish(off), Some(false), "{off:?}");
        }
        assert_eq!(boolish("maybe"), None);
        assert_eq!(boolish(""), None);
    }

    #[test]
    fn build_metadata_env_vars_are_not_config_knobs() {
        // `cargo run` puts build.rs' cargo:rustc-env values into the
        // environment it runs the binary with, so the config layer used
        // to print "ignoring DONSETCH_FEATURES: expected
        // DONSETCH_<SECTION>__<KEY>" for each one (#258). They carry no
        // section and no key, and they never were knobs.
        let (map, warnings, errors) = new_env_layer_from([
            (
                std::ffi::OsString::from("DONSETCH_FEATURES"),
                std::ffi::OsString::from("ocr,rerank,http"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_GIT_HASH"),
                std::ffi::OsString::from("deadbeefcafe"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_PDFIUM"),
                std::ffi::OsString::from("bundled, v1"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_TARGET"),
                std::ffi::OsString::from("x86_64-unknown-linux-gnu"),
            ),
        ]);

        assert!(map.is_empty(), "build metadata is not a setting");
        assert!(
            warnings.is_empty(),
            "no warning may name build metadata: {warnings:?}"
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[cfg(unix)]
    #[test]
    fn recognized_modern_env_rejects_non_utf8_without_echoing_the_value() {
        use std::os::unix::ffi::OsStringExt;

        let secret = b"secret-\xff-sentinel".to_vec();
        let (map, warnings, errors) = new_env_layer_from([(
            std::ffi::OsString::from("DONSETCH_FETCH__H3"),
            std::ffi::OsString::from_vec(secret),
        )]);

        assert!(map.is_empty());
        assert!(warnings.is_empty());
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("DONSETCH_FETCH__H3"));
        assert!(errors[0].contains("non-UTF-8"));
        assert!(!errors[0].contains("secret"), "value leaked: {}", errors[0]);
    }

    #[test]
    fn modern_env_collisions_fail_independently_of_snapshot_order() {
        let first = (
            std::ffi::OsString::from("DONSETCH_FETCH__H3"),
            std::ffi::OsString::from("first-value-sentinel"),
        );
        let second = (
            std::ffi::OsString::from("DONSETCH_fetch__h3"),
            std::ffi::OsString::from("second-value-sentinel"),
        );

        let (forward_map, forward_warnings, forward_errors) =
            new_env_layer_from([first.clone(), second.clone()]);
        let (reverse_map, reverse_warnings, reverse_errors) = new_env_layer_from([second, first]);

        assert!(forward_map.is_empty());
        assert!(reverse_map.is_empty());
        assert_eq!(forward_warnings, reverse_warnings);
        assert_eq!(forward_errors, reverse_errors);
        assert_eq!(forward_errors.len(), 1);
        let error = &forward_errors[0];
        assert!(error.contains("DONSETCH_FETCH__H3"), "{error}");
        assert!(error.contains("DONSETCH_fetch__h3"), "{error}");
        assert!(error.contains("fetch.h3"), "{error}");
        assert!(
            !error.contains("first-value-sentinel"),
            "value leaked: {error}"
        );
        assert!(
            !error.contains("second-value-sentinel"),
            "value leaked: {error}"
        );
    }

    #[test]
    fn modern_env_type_errors_name_variables_without_echoing_values() {
        let (_, warnings, errors) = new_env_layer_from([
            (
                std::ffi::OsString::from("DONSETCH_FETCH__H3"),
                std::ffi::OsString::from("boolean-value-sentinel"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_TRANSPORT__PORT"),
                std::ffi::OsString::from("integer-value-sentinel"),
            ),
        ]);

        assert!(warnings.is_empty());
        assert_eq!(errors.len(), 2);
        let diagnostic = errors.join("\n");
        assert!(diagnostic.contains("DONSETCH_FETCH__H3"));
        assert!(diagnostic.contains("DONSETCH_TRANSPORT__PORT"));
        assert!(!diagnostic.contains("boolean-value-sentinel"));
        assert!(!diagnostic.contains("integer-value-sentinel"));
    }

    #[test]
    fn every_fieldbook_entry_has_a_known_section() {
        for (section, key, _, _, _) in fieldbook() {
            match *section {
                "transport" | "mcp" | "paths" | "state" | "proxy" | "tls" | "persona" | "cli"
                | "fetch" | "bypass" | "search" | "browser" | "debug" | "rules" => {}
                other => panic!("unknown section {other} for {section}.{key}"),
            }
        }
    }

    #[test]
    fn defaults_are_valid() {
        validate(&DonsetchConfig::default()).expect("defaults must pass validation");
    }

    // Read off the struct, so a scalar added to RulesSection without a
    // fieldbook row fails here rather than as a "rules cannot be set
    // through the environment" error for its own env name.
    #[test]
    fn every_rules_scalar_has_a_fieldbook_entry() {
        let json = serde_json::to_value(crate::rules::RulesSection::default()).unwrap();
        let fields = json
            .as_object()
            .expect("RulesSection serializes as a table");
        assert!(
            fields.get("url").is_some_and(serde_json::Value::is_object),
            "the rule table must serialize as a table: {json}"
        );
        for (key, value) in fields {
            if value.is_object() {
                continue;
            }
            assert!(
                fieldbook()
                    .iter()
                    .any(|(s, k, _, _, _)| *s == "rules" && *k == key.as_str()),
                "rules.{key} has no fieldbook entry"
            );
        }
        // And no fieldbook row names a field RulesSection does not have.
        for (section, key, _, _, _) in fieldbook() {
            if *section == "rules" {
                assert!(
                    fields.get(*key).is_some_and(|v| !v.is_object()),
                    "fieldbook row rules.{key} is not a RulesSection scalar"
                );
            }
        }
    }

    fn config_with_rule(key: &str, rule: crate::rules::UrlRule) -> DonsetchConfig {
        let mut c = DonsetchConfig::default();
        c.rules.url.insert(key.to_string(), rule);
        c
    }

    #[test]
    fn validate_rejects_a_deny_rule_without_a_usable_message() {
        use crate::rules::{RuleAction, UrlRule};
        for message in [None, Some(""), Some("  ")] {
            let c = config_with_rule(
                "example.com",
                UrlRule {
                    action: RuleAction::Deny,
                    message: message.map(str::to_string),
                    ..UrlRule::default()
                },
            );
            match validate(&c) {
                Err(ConfigError::Validate(text)) => assert!(
                    text.contains("[rules.url.\"example.com\"]"),
                    "{message:?}: the error must name the rule: {text}"
                ),
                other => panic!("{message:?} must fail validation, got {other:?}"),
            }
        }
        // A key the compiler rejects fails validate() the same way.
        let c = config_with_rule("example.com:8080", UrlRule::default());
        assert!(
            matches!(validate(&c), Err(ConfigError::Validate(_))),
            "a key with a port must fail validation"
        );
    }

    #[test]
    fn validate_accepts_an_allow_rule_without_a_message() {
        use crate::rules::{RuleAction, UrlRule};
        let c = config_with_rule(
            "example.com",
            UrlRule {
                action: RuleAction::Allow,
                message: None,
                ..UrlRule::default()
            },
        );
        validate(&c).expect("an allow rule needs no message");
        let c = config_with_rule(
            "example.com",
            UrlRule {
                action: RuleAction::Deny,
                message: Some("Use the preprint copy instead.".into()),
                ..UrlRule::default()
            },
        );
        validate(&c).expect("a deny rule with a message is valid");
    }

    #[test]
    fn crawl_denied_urls_per_rule_is_bounded() {
        let mut c = DonsetchConfig::default();
        for ok in [0, 20, 200] {
            c.rules.crawl_denied_urls_per_rule = ok;
            validate(&c).unwrap_or_else(|e| panic!("{ok} must be valid: {e}"));
        }
        c.rules.crawl_denied_urls_per_rule = 201;
        match validate(&c) {
            Err(ConfigError::Validate(text)) => {
                assert!(text.contains("rules.crawl_denied_urls_per_rule"), "{text}")
            }
            other => panic!("201 must fail validation, got {other:?}"),
        }
    }

    #[test]
    fn rules_env_names_other_than_its_scalars_are_errors() {
        for name in [
            "DONSETCH_RULES__URL__BANNED",
            "DONSETCH_RULES__URL",
            "DONSETCH_RULES",
            "DONSETCH_RULES__BOGUS",
            "DONSETCH_rules__url__example",
        ] {
            let (map, warnings, errors) = new_env_layer_from([(
                std::ffi::OsString::from(name),
                std::ffi::OsString::from("deny"),
            )]);
            assert!(map.is_empty(), "{name} must set nothing");
            assert!(
                warnings.is_empty(),
                "{name} must not get the generic warning: {warnings:?}"
            );
            assert_eq!(
                errors,
                vec![format!(
                    "{name}: rules cannot be set through the environment.\n\nPut them in donsetch.toml as [rules.url.\"<pattern>\"]."
                )]
            );
        }
    }

    #[test]
    fn rules_scalars_take_the_normal_env_path() {
        let (map, warnings, errors) = new_env_layer_from([
            (
                std::ffi::OsString::from("DONSETCH_RULES__MODE"),
                std::ffi::OsString::from("off"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_RULES__CRAWL_DENIED_URLS_PER_RULE"),
                std::ffi::OsString::from("5"),
            ),
        ]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(errors.is_empty(), "{errors:?}");
        let config::ValueKind::Table(rules) = &map.get("rules").expect("rules section").kind else {
            panic!("rules must be a table");
        };
        assert_eq!(
            rules["mode"].clone().into_string().unwrap(),
            "off",
            "rules.mode"
        );
        assert_eq!(rules["mode"].origin(), Some("DONSETCH_RULES__MODE"));
        assert_eq!(
            rules["crawl_denied_urls_per_rule"]
                .clone()
                .into_int()
                .unwrap(),
            5
        );
    }

    #[test]
    fn origin_of_path_reaches_rule_fields_per_leaf() {
        use config::Source as _;
        let layer = |toml: &str, origin: &str| {
            let mut map = config::File::from_str(toml, config::FileFormat::Toml)
                .collect()
                .expect("toml layer");
            restamp_origins(&mut map, &Some(origin.to_string()));
            MapSource(map)
        };
        let lower = layer(
            "[fetch]\nh3 = true\n\n[rules.url.\"banned.example\"]\naction = \"deny\"\nmessage = \"lower\"\n",
            "file:lower.toml",
        );
        let upper = layer(
            "[rules.url.\"banned.example\"]\nmessage = \"upper\"\n",
            "file:upper.toml",
        );
        let merged = config::Config::builder()
            .add_source(lower)
            .add_source(upper)
            .build()
            .expect("merge")
            .collect()
            .expect("collect");
        let loaded = Loaded {
            config: DonsetchConfig::default(),
            warnings: Vec::new(),
            file: None,
            merged,
        };

        assert_eq!(
            loaded.origin_of_path(&["rules", "url", "banned.example", "action"]),
            Some("file:lower.toml")
        );
        assert_eq!(
            loaded.origin_of_path(&["rules", "url", "banned.example", "message"]),
            Some("file:upper.toml"),
            "a field overridden by a higher layer carries that layer's origin"
        );
        assert_eq!(
            loaded.origin_of_path(&["rules", "url", "banned.example", "tier"]),
            None,
            "a field no layer set has no origin"
        );
        assert_eq!(
            loaded.origin_of_path(&["fetch", "h3"]),
            Some("file:lower.toml")
        );
        assert_eq!(loaded.origin_of("fetch.h3"), Some("file:lower.toml"));
        // Below a leaf, and the empty path, are no path at all.
        assert_eq!(loaded.origin_of_path(&["fetch", "h3", "deeper"]), None);
        assert_eq!(loaded.origin_of_path(&[]), None);
        // The dotted spelling cannot address a rule: its key has dots.
        assert_eq!(loaded.origin_of("rules.url.banned.example.message"), None);
    }

    // Sets DONSETCH_CONFIG, a process-wide variable: depends on
    // nextest's process per test.
    #[test]
    fn a_rule_table_in_the_file_layer_loads_with_per_field_origins() {
        use crate::rules::{DenyKind, RuleAction};
        let guard = clean_env();
        let path = write_cfg(
            &std::env::temp_dir(),
            "[rules.url.\"banned.example\"]\naction = \"deny\"\nmessage = \"Bans the IP; use another source.\"\nkind = \"permanent\"\n",
        );
        set_env("DONSETCH_CONFIG", &path);
        let loaded = load().unwrap_or_else(|e| panic!("a valid rule must load: {e}"));
        let rule = loaded
            .config
            .rules
            .url
            .get("banned.example")
            .expect("the rule is keyed by its pattern, dots and all");
        assert_eq!(rule.action, RuleAction::Deny);
        assert_eq!(
            rule.message.as_deref(),
            Some("Bans the IP; use another source.")
        );
        assert_eq!(rule.kind, DenyKind::Permanent);
        assert!(rule.enabled, "enabled defaults to true");

        let file_origin = format!("file:{}", path.display());
        for field in ["action", "message", "kind"] {
            assert_eq!(
                loaded.origin_of_path(&["rules", "url", "banned.example", field]),
                Some(file_origin.as_str()),
                "{field}"
            );
        }
        assert_eq!(
            loaded.origin_of_path(&["rules", "url", "banned.example", "enabled"]),
            None,
            "a field the file did not write has no origin"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        drop(guard);
    }

    // Sets DONSETCH_CONFIG, a process-wide variable: depends on
    // nextest's process per test.
    #[test]
    fn a_bad_rule_in_the_file_fails_the_load_naming_the_file() {
        let guard = clean_env();
        let path = write_cfg(
            &std::env::temp_dir(),
            "[rules.url.\"banned.example\"]\naction = \"deny\"\nmessage = \"  \"\n",
        );
        set_env("DONSETCH_CONFIG", &path);
        match load() {
            Err(ConfigError::File {
                path: reported,
                message,
            }) => {
                assert_eq!(reported, path.display().to_string());
                assert!(
                    message.contains("[rules.url.\"banned.example\"]"),
                    "wrong file error: {message}"
                );
            }
            Err(other) => panic!("the error must be attributed to the file, got {other}"),
            Ok(_) => panic!("a deny rule with a blank message must fail the load"),
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        drop(guard);
    }

    // Sets DONSETCH_RULES__* variables, which are process-wide: depends
    // on nextest's process per test.
    #[test]
    fn rules_scalars_from_env_load_and_show_their_origin() {
        use crate::rules::RulesMode;
        let guard = clean_env();
        set_env("DONSETCH_RULES__MODE", "off");
        let loaded = load().unwrap_or_else(|e| panic!("mode=off must load: {e}"));
        assert_eq!(loaded.config.rules.mode, RulesMode::Off);
        let (_, _, value, origin) = origins(&loaded.merged, &loaded.config)
            .into_iter()
            .find(|(section, key, _, _)| *section == "rules" && *key == "mode")
            .expect("rules.mode row");
        assert_eq!(value, "\"off\"");
        assert_eq!(origin, "DONSETCH_RULES__MODE");

        // A cap out of range through env is a validation error.
        set_env("DONSETCH_RULES__CRAWL_DENIED_URLS_PER_RULE", "201");
        match load() {
            Err(ConfigError::Validate(message)) => assert!(
                message.contains("rules.crawl_denied_urls_per_rule"),
                "{message}"
            ),
            Err(other) => panic!("wrong error: {other}"),
            Ok(_) => panic!("201 must fail the load"),
        }
        unset_env("DONSETCH_RULES__CRAWL_DENIED_URLS_PER_RULE");

        // A rule through env fails the whole load, before validation.
        set_env("DONSETCH_RULES__URL__BANNED", "deny");
        match load() {
            Err(ConfigError::Env(message)) => assert!(
                message.starts_with(
                    "DONSETCH_RULES__URL__BANNED: rules cannot be set through the environment."
                ),
                "{message}"
            ),
            Err(other) => panic!("wrong error: {other}"),
            Ok(_) => panic!("a rule set through env must fail the load"),
        }
        drop(guard);
    }

    #[test]
    fn put_builds_nested_tables_and_overwrites_leaves() {
        let mut m = VMap::new();
        put(&mut m, "fetch.h3", true.into(), "A");
        put(&mut m, "fetch.h3", false.into(), "B");
        put(&mut m, "fetch.pdf_max_mb", 5i64.into(), "C");
        let fetch = m.get("fetch").expect("fetch section in map");
        let fetch_str = fetch.to_string();
        assert!(fetch_str.contains("h3"), "{fetch_str}");
        assert!(fetch_str.contains("false"), "{fetch_str}");
        assert!(fetch_str.contains("pdf_max_mb"), "{fetch_str}");
        assert!(fetch_str.contains(" => 5"), "{fetch_str}");
    }

    #[cfg(unix)]
    #[test]
    fn write_private_creates_owner_only() {
        let dir =
            std::env::temp_dir().join(format!("donsetch-write-private-{}-new", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("secret.json");

        write_private(&p, b"{\"key\":\"s3cr3t\"}").unwrap();

        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&p).unwrap(), b"{\"key\":\"s3cr3t\"}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_private_tightens_an_existing_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "donsetch-write-private-{}-existing",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("secret.json");
        std::fs::write(&p, "old and longer content").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();

        write_private(&p, b"new").unwrap();

        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_max_pages_defaults_and_validation() {
        let mut cfg = DonsetchConfig::default();

        assert_eq!(cfg.fetch.pdf_max_pages, 500);
        assert!(validate(&cfg).is_ok());

        for pages in [1, 3000, 10000] {
            cfg.fetch.pdf_max_pages = pages;
            assert!(validate(&cfg).is_ok());
        }

        for pages in [0, 10001] {
            cfg.fetch.pdf_max_pages = pages;
            assert!(validate(&cfg).is_err());
        }

        let parsed = validate_toml_document("[fetch]\npdf_max_pages = 3000\n")
            .expect("valid PDF page limit");

        assert_eq!(parsed.fetch.pdf_max_pages, 3000);

        let (map, warnings, errors) = new_env_layer_from(vec![(
            std::ffi::OsString::from("DONSETCH_FETCH__PDF_MAX_PAGES"),
            std::ffi::OsString::from("3000"),
        )]);

        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(errors.is_empty(), "{errors:?}");
        assert!(map.contains_key("fetch"));
    }

    #[test]
    fn issue_470_search_timeout_ms_defaults_loads_and_validates() {
        let def = DonsetchConfig::default();
        assert_eq!(def.search.timeout_ms, 4000);
        assert!(validate(&def).is_ok());

        let mut custom = def.clone();
        custom.search.timeout_ms = 12_000;
        assert!(validate(&custom).is_ok());

        let mut too_low = def.clone();
        too_low.search.timeout_ms = 500;
        assert!(validate(&too_low).is_err());

        let mut too_high = def;
        too_high.search.timeout_ms = 300_000;
        assert!(validate(&too_high).is_err());

        // Typed env override DONSETCH_SEARCH__TIMEOUT_MS.
        let (map, warnings, errors) = new_env_layer_from(vec![(
            std::ffi::OsString::from("DONSETCH_SEARCH__TIMEOUT_MS"),
            std::ffi::OsString::from("15000"),
        )]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(errors.is_empty(), "{errors:?}");
        assert!(map.contains_key("search"));
    }

    #[test]
    fn issue_478_search_sequential_and_wave_size_defaults_load_and_validate() {
        let def = DonsetchConfig::default();
        assert!(!def.search.sequential);
        assert_eq!(def.search.wave_size, 3);
        assert!(validate(&def).is_ok());

        let mut seq = def.clone();
        seq.search.sequential = true;
        seq.search.wave_size = 1;
        assert!(validate(&seq).is_ok());

        let mut zero_wave = def.clone();
        zero_wave.search.wave_size = 0;
        assert!(validate(&zero_wave).is_err());

        let mut huge_wave = def.clone();
        huge_wave.search.wave_size = 9;
        assert!(validate(&huge_wave).is_err());

        let (map, warnings, errors) = new_env_layer_from(vec![
            (
                std::ffi::OsString::from("DONSETCH_SEARCH__SEQUENTIAL"),
                std::ffi::OsString::from("true"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_SEARCH__WAVE_SIZE"),
                std::ffi::OsString::from("1"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_SEARCH__REQUEST_BUDGET"),
                std::ffi::OsString::from("8"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_SEARCH__TIE_WINDOW"),
                std::ffi::OsString::from("0.25"),
            ),
            (
                std::ffi::OsString::from("DONSETCH_SEARCH__ENRICH"),
                std::ffi::OsString::from("true"),
            ),
        ]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(errors.is_empty(), "{errors:?}");
        let config::ValueKind::Table(search) = &map.get("search").expect("search section").kind
        else {
            panic!("search table expected");
        };
        assert!(search["sequential"].clone().into_bool().unwrap());
        assert_eq!(search["wave_size"].clone().into_int().unwrap(), 1);
        assert_eq!(search["request_budget"].clone().into_int().unwrap(), 8);
        assert!((search["tie_window"].clone().into_float().unwrap() - 0.25).abs() < 1e-9);
        assert!(search["enrich"].clone().into_bool().unwrap());
    }

    #[test]
    fn set_file_values_preserves_comments_validates_and_unsets() {
        let _guard = clean_env();
        let initial = "# operator note\n[search]\n# keep me\ntimeout_ms = 4000\n";
        let path = write_cfg(&std::env::temp_dir(), initial);
        set_env("DONSETCH_CONFIG", &path);

        set_file_values(&[
            ("search", "sequential", TomlEditValue::Bool(true)),
            ("search", "wave_size", TomlEditValue::Int(1)),
            ("search", "timeout_ms", TomlEditValue::Int(15_000)),
            (
                "search",
                "searxng_url",
                TomlEditValue::Str("http://127.0.0.1:8080".into()),
            ),
        ])
        .expect("valid write succeeds");

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# operator note"));
        assert!(text.contains("# keep me"));
        let loaded = load().expect("written file loads cleanly");
        assert!(loaded.config.search.sequential);
        assert_eq!(loaded.config.search.wave_size, 1);
        assert_eq!(loaded.config.search.timeout_ms, 15_000);
        assert_eq!(loaded.config.search.searxng_url, "http://127.0.0.1:8080");

        // Invalid value is rejected before touching disk.
        let bad = set_file_values(&[("search", "wave_size", TomlEditValue::Int(0))]);
        assert!(bad.is_err());
        let after_bad = load().expect("file remains valid");
        assert_eq!(after_bad.config.search.wave_size, 1);

        // Unset removes the key so it returns to default.
        set_file_values(&[
            ("search", "sequential", TomlEditValue::Unset),
            ("search", "wave_size", TomlEditValue::Unset),
        ])
        .expect("unset succeeds");
        let reset = load().expect("loads after unset");
        assert!(!reset.config.search.sequential);
        assert_eq!(reset.config.search.wave_size, 3);

        // Rule upsert and remove roundtrip cleanly.
        let rule = crate::rules::UrlRule {
            enabled: true,
            action: crate::rules::RuleAction::Deny,
            message: Some("Blocked by policy".into()),
            kind: crate::rules::DenyKind::Permanent,
            reason: Some("policy_test".into()),
        };
        upsert_file_rule("blocked.example", &rule).expect("rule upsert succeeds");
        let with_rule = load().expect("loads with rule");
        assert_eq!(with_rule.config.rules.url.len(), 1);
        assert_eq!(
            with_rule.config.rules.url["blocked.example"]
                .message
                .as_deref(),
            Some("Blocked by policy")
        );
        remove_file_rule("blocked.example").expect("rule remove succeeds");
        let without_rule = load().expect("loads after rule remove");
        assert!(without_rule.config.rules.url.is_empty());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn apply_toml_edits_handles_multiline_arrays_and_commented_headers() {
        let initial = "\
[ search ] # slow-link overrides
timeout_ms = 4000

[proxy]
pool = [
  \"http://127.0.0.1:8080\",
  \"http://127.0.0.1:8081\",
]
crawl_rotate = true
";
        let updated = apply_toml_edits(
            initial,
            &[
                ("search", "sequential", TomlEditValue::Bool(true)),
                (
                    "proxy",
                    "pool",
                    TomlEditValue::List(vec!["http://127.0.0.1:9090".into()]),
                ),
            ],
        );
        let parsed = validate_toml_document(&updated)
            .unwrap_or_else(|e| panic!("updated TOML must remain valid ({e}):\n{updated}"));
        assert!(parsed.search.sequential);
        assert_eq!(parsed.proxy.pool, vec!["http://127.0.0.1:9090"]);
        assert!(parsed.proxy.crawl_rotate);
        // Existing commented section header is reused, not duplicated.
        assert_eq!(updated.matches("search").count(), 1, "{updated}");
    }

    #[test]
    fn browser_lanes_validated_and_url_masking_scopes_to_authority() {
        let mut cfg = DonsetchConfig::default();
        cfg.browser.lanes = 0;
        assert!(validate(&cfg).is_err());
        cfg.browser.lanes = 5;
        assert!(validate(&cfg).is_err());
        cfg.browser.lanes = 2;
        assert!(validate(&cfg).is_ok());

        // Invalid cdp_url error must not echo embedded basic-auth credentials.
        cfg.browser.cdp_url = "ftp://alice:supersecret@127.0.0.1:9222".into();
        let err = validate(&cfg).unwrap_err().to_string();
        assert!(
            !err.contains("supersecret"),
            "leaked secret in error: {err}"
        );

        // '@' in the path of a credential-free URL must not be masked.
        assert_eq!(
            mask_url_secret("https://example.com/@user/search"),
            "https://example.com/@user/search"
        );
        assert_eq!(
            mask_url_secret("https://alice:secret@example.com/@user"),
            "https://***@example.com/@user"
        );
    }
}
