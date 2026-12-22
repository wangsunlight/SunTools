use crate::{
    AppConfig, FrecencyStore, PluginStatus, PluginStore, PluginSummary, storage::JsonStore,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use suntools_plugin::{
    ExecuteResult, FuzzyScorer, ItemKind, PinyinText, PluginRegistry, RESULT_LIMIT, SearchItem,
    SearchQuery, SmartMatchKind, ToolProvider, compare_rank, pin_key, to_pinyin_text,
    with_fuzzy_scorer,
};

struct IndexedFeature {
    item: SearchItem,
    pin: String,
    pinnable: bool,
    search: Option<FeatureSearch>,
}

impl IndexedFeature {
    fn matches_id(&self, key: &str) -> bool {
        self.item.id == key || self.pin == key
    }
}

struct FeatureSearch {
    title: PinyinText,
    explain: PinyinText,
    keywords: Vec<PinyinText>,
}

impl FeatureSearch {
    fn score(&self, query: &str, scorer: &mut FuzzyScorer) -> Option<f64> {
        if self
            .keywords
            .iter()
            .any(|kw| kw.raw.eq_ignore_ascii_case(query))
        {
            return Some(1500.);
        }
        let title = scorer.score_pinyin(query, &self.title).map(|s| s + 40.);
        let explain = scorer.score_pinyin(query, &self.explain).map(|s| s * 0.75);
        self.keywords
            .iter()
            .filter_map(|kw| scorer.score_pinyin(query, kw).map(|s| s + 20.))
            .chain(title)
            .chain(explain)
            .reduce(f64::max)
    }
}

/// Keep non-application rows displaced by the limit so a rescan never needs to
/// re-run a dynamic provider (e.g. a password or UUID generator).
#[derive(Default)]
pub struct SearchResults {
    pub items: Vec<SearchItem>,
    displaced: Vec<SearchItem>,
    kind: Option<SmartMatchKind>,
}

impl SearchResults {
    pub fn from_items(items: Vec<SearchItem>) -> Self {
        Self {
            items,
            displaced: Vec::new(),
            kind: None,
        }
    }
}

impl std::ops::Deref for SearchResults {
    type Target = [SearchItem];
    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|e| e.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct PluginState {
    registry: PluginRegistry,
    indexed_features: Vec<IndexedFeature>,
}

/// Central launcher engine aggregating manifests, dynamic providers, smart matchers, frecency,
/// and installable/uninstallable plugin lifecycle management.
pub struct SunToolsEngine {
    storage: JsonStore,
    plugins: PluginStore,
    config: RwLock<AppConfig>,
    /// Pre-built `Arc<HashSet<String>>` snapshot of `config.disabled_plugins` for zero-alloc search.
    disabled_plugins: RwLock<Arc<HashSet<String>>>,
    frecency: FrecencyStore,
    plugin_state: RwLock<PluginState>,
    /// Monotonically incremented on every config or plugin registry mutation so UI caches
    /// can validate freshness with a single acquire atomic load (zero lock acquisitions).
    state_version: AtomicU64,
}

impl SunToolsEngine {
    pub fn open(data_dir: &Path) -> Result<Self> {
        let storage = JsonStore::open(data_dir)?;
        let plugins = PluginStore::new(data_dir);
        let config = AppConfig::load(&storage);
        let disabled: HashSet<String> = config.disabled_plugins.iter().cloned().collect();
        let frecency = FrecencyStore::load(storage.clone())?;
        Ok(Self {
            storage,
            plugins,
            config: RwLock::new(config),
            disabled_plugins: RwLock::new(Arc::new(disabled)),
            frecency,
            plugin_state: RwLock::new(PluginState::default()),
            state_version: AtomicU64::new(1),
        })
    }

    pub fn state_version(&self) -> u64 {
        self.state_version.load(Ordering::Acquire)
    }

    pub fn plugin_store(&self) -> &PluginStore {
        &self.plugins
    }

    pub fn flush_usage(&self) -> Result<()> {
        self.frecency.flush()
    }

    pub fn config(&self) -> AppConfig {
        read_lock(&self.config).clone()
    }

    pub fn update_config(&self, mut next: AppConfig) -> Result<()> {
        let mut current = write_lock(&self.config);
        anyhow::ensure!(!current.read_only, "原配置受保护，请重启后重试");
        next.recovery_notice = None;
        next.save(&self.storage)?;
        let disabled: HashSet<String> = next.disabled_plugins.iter().cloned().collect();
        *current = next;
        *write_lock(&self.disabled_plugins) = Arc::new(disabled);
        self.state_version.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Atomically mutates and persists the configuration under the config write lock,
    /// eliminating read-modify-write races across concurrent callers.
    pub fn mutate_config<R>(&self, mutate: impl FnOnce(&mut AppConfig) -> R) -> Result<R> {
        let mut current = write_lock(&self.config);
        anyhow::ensure!(!current.read_only, "原配置受保护，请重启后重试");
        let mut next = current.clone();
        next.recovery_notice = None;
        let outcome = mutate(&mut next);
        next.save(&self.storage)?;
        let disabled: HashSet<String> = next.disabled_plugins.iter().cloned().collect();
        *current = next;
        *write_lock(&self.disabled_plugins) = Arc::new(disabled);
        self.state_version.fetch_add(1, Ordering::Release);
        Ok(outcome)
    }

    pub fn record_use(&self, item_id: &str) {
        self.frecency.record_use(item_id);
    }

    /// Read only the fields needed for this frame. The callback holds a read lock.
    pub fn with_config<T>(&self, f: impl FnOnce(&AppConfig) -> T) -> T {
        f(&read_lock(&self.config))
    }

    fn disabled_plugin_set(&self) -> Arc<HashSet<String>> {
        Arc::clone(&read_lock(&self.disabled_plugins))
    }

    pub fn is_plugin_disabled(&self, plugin_id: &str) -> bool {
        let disabled = read_lock(&self.disabled_plugins);
        !disabled.is_empty() && disabled.contains(plugin_id)
    }

    /// Enables or disables a plugin in-place and persists the change to `config.json`.
    pub fn set_plugin_enabled(&self, plugin_id: &str, enabled: bool) -> Result<()> {
        anyhow::ensure!(
            suntools_plugin::is_valid_plugin_id(plugin_id),
            "插件 ID 格式无效：{plugin_id}"
        );
        self.mutate_config(|cfg| {
            if enabled {
                cfg.disabled_plugins.retain(|id| id != plugin_id);
            } else if !cfg.disabled_plugins.iter().any(|id| id == plugin_id) {
                cfg.disabled_plugins.push(plugin_id.to_owned());
            }
        })
    }

    pub fn feature_item_by_id(&self, id: &str) -> Option<SearchItem> {
        let disabled = self.disabled_plugin_set();
        read_lock(&self.plugin_state)
            .indexed_features
            .iter()
            .find(|f| !disabled.contains(&f.item.plugin_id) && f.matches_id(id))
            .map(|f| f.item.clone())
    }

    pub fn has_feature(&self, id: &str) -> bool {
        let disabled = self.disabled_plugin_set();
        read_lock(&self.plugin_state)
            .indexed_features
            .iter()
            .any(|f| !disabled.contains(&f.item.plugin_id) && f.matches_id(id))
    }

    /// Returns `(pin_key, title)` for every enabled, pinnable feature across built-in and
    /// installed marketplace plugins.
    pub fn pinnable_features(&self) -> Vec<(String, String)> {
        let disabled = self.disabled_plugin_set();
        read_lock(&self.plugin_state)
            .indexed_features
            .iter()
            .filter(|f| f.pinnable && !disabled.contains(&f.item.plugin_id))
            .map(|f| (f.pin.clone(), f.item.title.clone()))
            .collect()
    }

    pub fn register_provider<P: ToolProvider + 'static>(&self, provider: P) {
        self.register_provider_arc(Arc::new(provider));
    }

    pub fn register_provider_arc(&self, provider: Arc<dyn ToolProvider>) {
        if let Err(err) = self.try_register_provider_arc(provider) {
            tracing::warn!("refusing to register provider with invalid manifest: {err}");
        }
    }

    /// Validates the provider manifest, then atomically updates both indexed features and
    /// the live provider registry under a single write lock.
    pub fn try_register_provider_arc(&self, provider: Arc<dyn ToolProvider>) -> Result<(), String> {
        let manifest = provider.manifest();
        manifest.validate()?;
        let match_in_search = provider.match_manifest_in_search();
        let mut new_features = Vec::with_capacity(manifest.features.len());
        for feat in &manifest.features {
            let search = match_in_search.then(|| FeatureSearch {
                title: to_pinyin_text(&feat.title),
                explain: to_pinyin_text(&feat.explain),
                keywords: feat
                    .cmds
                    .iter()
                    .map(|value| to_pinyin_text(value))
                    .collect(),
            });
            let icon = feat.icon.clone().unwrap_or_else(|| manifest.icon.clone());
            new_features.push(IndexedFeature {
                pin: pin_key(&manifest.id, &feat.code),
                pinnable: feat.pinnable,
                item: SearchItem {
                    id: format!("feat:{}:{}", manifest.id, feat.code),
                    plugin_id: manifest.id.clone(),
                    feature_code: feat.code.clone(),
                    kind: ItemKind::Tool,
                    title: feat.title.clone(),
                    subtitle: Some(feat.explain.clone()),
                    icon: Some(icon),
                    icon_path: None,
                    score: 0.,
                    payload: Value::Null,
                },
                search,
            });
        }

        let replaced = {
            let mut state = write_lock(&self.plugin_state);
            state
                .indexed_features
                .retain(|f| f.item.plugin_id != manifest.id);
            state.indexed_features.extend(new_features);
            let replaced = state.registry.register_arc(provider);
            self.state_version.fetch_add(1, Ordering::Release);
            replaced
        };
        if let Some(old) = replaced {
            old.on_unload();
        }
        Ok(())
    }

    /// Hot-unregisters a loaded provider and removes all of its indexed features atomically.
    pub fn unregister_provider(&self, plugin_id: &str) -> bool {
        let removed = {
            let mut state = write_lock(&self.plugin_state);
            state
                .indexed_features
                .retain(|f| f.item.plugin_id != plugin_id);
            let removed = state.registry.unregister(plugin_id);
            self.state_version.fetch_add(1, Ordering::Release);
            removed
        };
        if let Some(provider) = removed {
            provider.on_unload();
            true
        } else {
            false
        }
    }

    /// Removes an external plugin from disk first so disk deletion failures never leave the
    /// in-memory registry half-unloaded, then unregisters it and prunes config references.
    pub fn uninstall_plugin(&self, plugin_id: &str, purge_data: bool) -> Result<bool> {
        anyhow::ensure!(
            suntools_plugin::is_valid_plugin_id(plugin_id),
            "插件 ID 格式无效：{plugin_id}"
        );
        anyhow::ensure!(!plugin_id.starts_with("builtin."), "内置插件不支持卸载");

        let removed_dir = self.plugins.uninstall(plugin_id, purge_data)?;
        let was_loaded = self.unregister_provider(plugin_id);

        let pin_prefix = format!("plugin:{plugin_id}:");
        let has_cfg_refs = self.with_config(|cfg| {
            !cfg.read_only
                && (cfg.disabled_plugins.iter().any(|id| id == plugin_id)
                    || cfg
                        .pinned_home_items
                        .iter()
                        .any(|pin| pin.starts_with(&pin_prefix))
                    || cfg
                        .other_preset_pins
                        .as_ref()
                        .is_some_and(|pins| pins.iter().any(|pin| pin.starts_with(&pin_prefix))))
        });
        if has_cfg_refs
            && let Err(err) = self.mutate_config(|cfg| {
                cfg.disabled_plugins.retain(|id| id != plugin_id);
                cfg.pinned_home_items
                    .retain(|pin| !pin.starts_with(&pin_prefix));
                if let Some(other) = &mut cfg.other_preset_pins {
                    other.retain(|pin| !pin.starts_with(&pin_prefix));
                }
            })
        {
            tracing::warn!("failed to prune uninstalled plugin config entries: {err:#}");
        }
        Ok(was_loaded || removed_dir)
    }

    /// Dispatches `ToolProvider::execute` for an enabled plugin feature.
    /// Should be invoked off the UI thread because external runtimes may block.
    pub fn execute_plugin(
        &self,
        plugin_id: &str,
        feature_code: &str,
        payload: &Value,
    ) -> Result<ExecuteResult, String> {
        if self.is_plugin_disabled(plugin_id) {
            return Err("该插件已被禁用".into());
        }
        let provider = read_lock(&self.plugin_state)
            .registry
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| format!("未找到插件：{plugin_id}"))?;
        let mut result = provider.execute(feature_code, payload)?;
        if let ExecuteResult::ShowList { items } = &mut result {
            sanitize_provider_items(provider.manifest(), items);
        }
        Ok(result)
    }

    /// Lists all loaded built-in providers and installed marketplace/local plugins with live status.
    pub fn list_plugins(&self) -> Vec<PluginSummary> {
        let disabled = self.disabled_plugin_set();
        let installed = self.plugins.list_installed();
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        for provider in read_lock(&self.plugin_state).registry.providers() {
            let m = provider.manifest();
            seen.insert(m.id.clone());
            let install_dir = installed
                .iter()
                .find(|entry| entry.id == m.id)
                .map(|entry| entry.install_dir.clone());
            let status = if disabled.contains(&m.id) {
                PluginStatus::Disabled
            } else {
                PluginStatus::Enabled
            };
            out.push(PluginSummary {
                id: m.id.clone(),
                name: m.name.clone(),
                version: m.version.clone(),
                description: m.description.clone(),
                icon: m.icon.clone(),
                manifest: Some(m.clone()),
                status,
                install_dir,
                removable: !m.is_builtin(),
            });
        }

        for entry in installed {
            if !seen.insert(entry.id.clone()) {
                continue;
            }
            match entry.manifest {
                Ok(m) => {
                    let status = if disabled.contains(&m.id) {
                        PluginStatus::Disabled
                    } else {
                        PluginStatus::NotLoaded
                    };
                    out.push(PluginSummary {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        version: m.version.clone(),
                        description: m.description.clone(),
                        icon: m.icon.clone(),
                        manifest: Some(m),
                        status,
                        install_dir: Some(entry.install_dir),
                        removable: true,
                    });
                }
                Err(reason) => {
                    out.push(PluginSummary {
                        id: entry.id.clone(),
                        name: entry.id,
                        version: String::new(),
                        description: String::new(),
                        icon: "sparkles".into(),
                        manifest: None,
                        status: PluginStatus::Failed(reason),
                        install_dir: Some(entry.install_dir),
                        removable: true,
                    });
                }
            }
        }
        out
    }

    /// Executes fast synchronous/in-memory queries (manifest tools, apps, calculator, smart match).
    pub fn search_fast(&self, input: &str) -> SearchResults {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return SearchResults::default();
        }
        let mut results = Vec::with_capacity(16);
        let disabled = self.disabled_plugin_set();
        let has_disabled = !disabled.is_empty();

        let bonus = self.frecency.bonuses();
        let mut query = SearchQuery::new(trimmed);
        if !query.is_url() {
            query.bonus = &bonus;
        }

        // 1. Smart recommendations from detected structured inputs.
        if let Some(kind) = &query.kind {
            match kind {
                SmartMatchKind::Json if !disabled.contains("builtin.json") => {
                    results.push(SearchItem {
                        id: "smart:builtin.json".into(),
                        plugin_id: "builtin.json".into(),
                        feature_code: "json.format".into(),
                        kind: ItemKind::SmartTool,
                        title: "格式化这段 JSON".into(),
                        subtitle: Some(format!("智能识别 · 约 {} 字节", trimmed.len())),
                        icon: Some("braces".into()),
                        icon_path: None,
                        score: 2600.0,
                        payload: json!({ "input": trimmed }),
                    });
                }
                SmartMatchKind::Jwt if !disabled.contains("builtin.crypto") => {
                    results.push(SearchItem {
                        id: "smart:builtin.crypto.jwt".into(),
                        plugin_id: "builtin.crypto".into(),
                        feature_code: "crypto.jwt".into(),
                        kind: ItemKind::SmartTool,
                        title: "解析这段 JWT Token".into(),
                        subtitle: Some("智能识别 · 查看 Header / Payload 与过期时间".into()),
                        icon: Some("key-round".into()),
                        icon_path: None,
                        score: 2550.0,
                        payload: json!({ "input": trimmed }),
                    });
                }
                SmartMatchKind::Url(_) => {
                    results.push(SearchItem {
                        id: format!("smart:url:{trimmed}"),
                        plugin_id: "builtin.inline".into(),
                        feature_code: "url.open".into(),
                        kind: ItemKind::System,
                        title: "在浏览器中打开链接".into(),
                        subtitle: None,
                        icon: Some("globe".into()),
                        icon_path: None,
                        score: 2000.0,
                        payload: json!({ "open": trimmed }),
                    });
                }
                _ => {}
            }
        }

        let static_start = results.len();
        // Capture indexed features and the O(1) provider slice snapshot under a single read lock
        // so searches never observe a torn view between features and providers.
        let providers = {
            let state = read_lock(&self.plugin_state);
            // Skip the entire fuzzy pass for large pasted inputs.
            if trimmed.len() <= 128 {
                with_fuzzy_scorer(|scorer| {
                    for feat in &state.indexed_features {
                        if has_disabled && disabled.contains(&feat.item.plugin_id) {
                            continue;
                        }
                        if let Some(search) = &feat.search
                            && let Some(score) = search.score(trimmed, scorer)
                        {
                            let mut item = feat.item.clone();
                            item.score = score;
                            if item.plugin_id == "builtin.qr" {
                                item.payload = json!({ "query": trimmed });
                            }
                            results.push(item);
                        }
                    }
                });
            }
            state.registry.snapshot()
        };

        for item in &mut results[static_start..] {
            item.score += bonus(&item.id);
        }
        for provider in providers.iter() {
            if has_disabled && disabled.contains(&provider.manifest().id) {
                continue;
            }
            results.extend(query_provider(provider.as_ref(), &query));
        }
        rank(results, query.kind)
    }

    pub fn refresh_apps(&self, input: &str, mut previous: SearchResults) -> SearchResults {
        if self.is_plugin_disabled("builtin.apps") {
            previous.items.retain(|item| item.kind != ItemKind::App);
            previous.items.append(&mut previous.displaced);
            return rank(previous.items, previous.kind);
        }
        let apps = read_lock(&self.plugin_state)
            .registry
            .get("builtin.apps")
            .cloned();
        let Some(apps) = apps else { return previous };
        let bonus = self.frecency.bonuses();
        let query = SearchQuery {
            text: input.trim(),
            bonus: if matches!(previous.kind, Some(SmartMatchKind::Url(_))) {
                &|_| 0.
            } else {
                &bonus
            },
            kind: previous.kind,
        };
        let mut fresh = query_provider(apps.as_ref(), &query);
        previous.items.retain(|item| item.kind != ItemKind::App);
        previous.items.append(&mut previous.displaced);
        previous.items.append(&mut fresh);
        rank(previous.items, query.kind)
    }
}

fn is_trusted_builtin(manifest: &suntools_plugin::PluginManifest) -> bool {
    manifest.is_builtin() && manifest.id.starts_with("builtin.")
}

/// Pins `plugin_id` to the declaring manifest and downgrades privileged `System`/`App`
/// kinds to `Tool` for non-builtin providers so external plugins cannot forge system
/// commands or direct shell-open actions via `query()` or `ExecuteResult::ShowList`.
fn sanitize_provider_items(manifest: &suntools_plugin::PluginManifest, items: &mut [SearchItem]) {
    if is_trusted_builtin(manifest) {
        return;
    }
    for item in items {
        item.plugin_id.clone_from(&manifest.id);
        if matches!(item.kind, ItemKind::System | ItemKind::App) {
            item.kind = ItemKind::Tool;
        }
    }
}

fn query_provider(provider: &dyn ToolProvider, query: &SearchQuery<'_>) -> Vec<SearchItem> {
    let mut rows = provider.query(query);
    sanitize_provider_items(provider.manifest(), &mut rows);
    for item in &mut rows {
        item.score += (query.bonus)(&item.id);
    }
    rows
}

fn rank(mut candidates: Vec<SearchItem>, kind: Option<SmartMatchKind>) -> SearchResults {
    candidates.sort_by(|a, b| compare_rank((a.score, &a.title, &a.id), (b.score, &b.title, &b.id)));
    let mut seen = HashSet::with_capacity(candidates.len().min(RESULT_LIMIT));
    let mut candidates = candidates.into_iter();
    let items = candidates
        .by_ref()
        .filter(|it| seen.insert(it.id.clone()))
        .take(RESULT_LIMIT)
        .collect();
    let displaced = candidates
        .by_ref()
        .filter(|it| it.kind != ItemKind::App && seen.insert(it.id.clone()))
        .collect();
    SearchResults {
        items,
        displaced,
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use suntools_plugin::{FeatureDef, FeatureMode, PluginManifest, PluginOrigin};

    struct DummyJson(PluginManifest);
    impl ToolProvider for DummyJson {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
    }

    struct DynamicOnlyProvider {
        manifest: PluginManifest,
    }
    impl ToolProvider for DynamicOnlyProvider {
        fn manifest(&self) -> &PluginManifest {
            &self.manifest
        }
        fn match_manifest_in_search(&self) -> bool {
            false
        }
    }

    #[test]
    fn engine_matches_smart_json_and_pinyin() {
        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        engine.register_provider(DummyJson(PluginManifest::builtin(
            "builtin.json",
            "braces",
            vec![FeatureDef {
                code: "json.format".into(),
                title: "JSON 格式化".into(),
                explain: "格式化、压缩与实时校验".into(),
                cmds: vec!["json".into()],
                mode: FeatureMode::BuiltinView,
                pinnable: true,
                icon: None,
            }],
        )));

        assert!(engine.search_fast("").is_empty());

        let hits = engine.search_fast(r#"{"hello":"world"}"#);
        assert_eq!(hits[0].plugin_id, "builtin.json");
        assert_eq!(hits[0].kind, ItemKind::SmartTool);

        let py_hits = engine.search_fast("gsh");
        assert!(py_hits.iter().any(|h| h.plugin_id == "builtin.json"));
    }

    #[test]
    fn rescans_restore_displaced_rows_without_repeating_dynamic_queries() {
        struct Provider(PluginManifest, Arc<AtomicBool>);
        impl ToolProvider for Provider {
            fn manifest(&self) -> &PluginManifest {
                &self.0
            }

            fn query(&self, _: &SearchQuery<'_>) -> Vec<SearchItem> {
                let app = self.0.id == "builtin.apps";
                let second_call = self.1.swap(true, Ordering::Relaxed);
                if app && second_call {
                    return Vec::new();
                }
                assert!(!second_call, "re-ran a non-app provider");
                let row = |id: String| SearchItem {
                    title: "Same name".into(),
                    id,
                    plugin_id: self.0.id.clone(),
                    feature_code: String::new(),
                    kind: if app { ItemKind::App } else { ItemKind::Inline },
                    subtitle: None,
                    icon: None,
                    icon_path: None,
                    score: if app { 100. } else { 10. },
                    payload: Value::Null,
                };
                if app {
                    (0..60)
                        .rev()
                        .chain([0])
                        .map(|n| row(format!("app:{n:02}")))
                        .collect()
                } else {
                    vec![row("inline:test".into())]
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        for id in ["builtin.apps", "test.generator"] {
            engine.register_provider(Provider(
                PluginManifest::builtin(id, "", vec![]),
                Arc::new(AtomicBool::new(false)),
            ));
        }
        engine.record_use("app:59");
        let hits = engine.search_fast("same");
        assert_eq!(hits.len(), RESULT_LIMIT);
        assert_eq!(hits.displaced.len(), 1);
        assert_eq!(hits[0].id, "app:59");
        assert_eq!(hits[1].id, "app:00");
        assert_eq!(hits[2].id, "app:01");
        assert_eq!(hits[RESULT_LIMIT - 1].id, "app:38");
        let refreshed = engine.refresh_apps("same", hits);
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].id, "inline:test");
    }

    #[test]
    fn empty_displaced_rows_release_large_application_buffers() {
        let rows = (0..5000)
            .map(|i| SearchItem {
                id: format!("app:{i}"),
                kind: ItemKind::App,
                title: i.to_string(),
                plugin_id: String::new(),
                feature_code: String::new(),
                score: 0.,
                icon: None,
                icon_path: None,
                subtitle: None,
                payload: json!(null),
            })
            .collect();
        let result = rank(rows, None);
        assert_eq!(result.len(), RESULT_LIMIT);
        assert_eq!(result.displaced.capacity(), 0);
    }

    #[test]
    fn register_provider_deduplicates_and_honors_match_manifest_in_search() {
        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        let mk_manifest = |title: &str| {
            PluginManifest::builtin(
                "builtin.color",
                "palette",
                vec![FeatureDef {
                    code: "color.convert".into(),
                    title: title.into(),
                    explain: "HEX/RGB".into(),
                    cmds: vec!["color".into()],
                    mode: FeatureMode::BuiltinView,
                    pinnable: true,
                    icon: None,
                }],
            )
        };

        engine.register_provider(DynamicOnlyProvider {
            manifest: mk_manifest("Old Title"),
        });
        engine.register_provider(DynamicOnlyProvider {
            manifest: mk_manifest("New Title"),
        });

        // Opt-out provider is skipped by static search but still resolvable by feature_item_by_id.
        assert!(engine.search_fast("color").is_empty());
        let item = engine
            .feature_item_by_id("feat:builtin.color:color.convert")
            .unwrap();
        assert_eq!(item.title, "New Title");
    }

    #[test]
    fn external_plugin_hot_lifecycle_disable_enable_execute_and_uninstall() {
        struct MarketplaceDemo {
            manifest: PluginManifest,
            unloads: Arc<AtomicUsize>,
        }
        impl ToolProvider for MarketplaceDemo {
            fn manifest(&self) -> &PluginManifest {
                &self.manifest
            }
            fn execute(
                &self,
                feature_code: &str,
                _payload: &Value,
            ) -> Result<ExecuteResult, String> {
                Ok(ExecuteResult::CopyText {
                    text: format!("ran:{feature_code}"),
                    toast: Some("已执行插件".into()),
                })
            }
            fn on_unload(&self) {
                self.unloads.fetch_add(1, Ordering::SeqCst);
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        let unloads = Arc::new(AtomicUsize::new(0));
        let mut manifest = PluginManifest::builtin(
            "community.weather",
            "globe",
            vec![FeatureDef {
                code: "today".into(),
                title: "今日天气".into(),
                explain: "查看本地天气".into(),
                cmds: vec!["weather".into()],
                mode: FeatureMode::Command,
                pinnable: true,
                icon: None,
            }],
        );
        manifest.origin = PluginOrigin::Marketplace {
            registry: None,
            package_sha256: None,
        };
        engine.register_provider(MarketplaceDemo {
            manifest,
            unloads: Arc::clone(&unloads),
        });

        // Searchable, pinnable, executable while enabled.
        let pin = "plugin:community.weather:today";
        assert!(engine.has_feature(pin));
        assert!(engine.pinnable_features().iter().any(|(k, _)| k == pin));
        assert!(
            engine
                .search_fast("weather")
                .iter()
                .any(|i| i.plugin_id == "community.weather")
        );
        let res = engine
            .execute_plugin("community.weather", "today", &Value::Null)
            .unwrap();
        assert!(matches!(res, ExecuteResult::CopyText { text, .. } if text == "ran:today"));

        // Pin to home config, then disable: stays in config, hidden from search & home.
        let mut cfg = engine.config();
        assert!(cfg.pin_home_item(pin).unwrap());
        engine.update_config(cfg).unwrap();
        engine
            .set_plugin_enabled("community.weather", false)
            .unwrap();
        assert!(!engine.has_feature(pin));
        assert!(engine.search_fast("weather").is_empty());
        assert!(
            engine
                .execute_plugin("community.weather", "today", &Value::Null)
                .is_err()
        );
        assert!(
            engine
                .list_plugins()
                .iter()
                .any(|p| p.id == "community.weather"
                    && p.status == PluginStatus::Disabled
                    && p.removable)
        );

        // Re-enable restores visibility.
        engine
            .set_plugin_enabled("community.weather", true)
            .unwrap();
        assert!(engine.has_feature(pin));

        // Uninstall triggers `on_unload`, removes from search, and prunes pin references.
        assert!(engine.uninstall_plugin("community.weather", true).unwrap());
        assert_eq!(unloads.load(Ordering::SeqCst), 1);
        assert!(engine.search_fast("weather").is_empty());
        assert!(!engine.config().pinned_home_items.iter().any(|p| p == pin));
    }

    #[test]
    fn search_fast_handles_large_catalog_within_budget() {
        struct SyntheticCatalog {
            manifest: PluginManifest,
            entries: Vec<(String, PinyinText)>,
        }
        impl ToolProvider for SyntheticCatalog {
            fn manifest(&self) -> &PluginManifest {
                &self.manifest
            }
            fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
                with_fuzzy_scorer(|scorer| {
                    self.entries
                        .iter()
                        .filter_map(|(id, py)| {
                            let score = scorer.score_pinyin(query.text, py)?;
                            Some(SearchItem {
                                id: id.clone(),
                                plugin_id: self.manifest.id.clone(),
                                feature_code: "apps.launch".into(),
                                kind: ItemKind::App,
                                title: py.raw.clone(),
                                subtitle: None,
                                icon: None,
                                icon_path: None,
                                score,
                                payload: Value::Null,
                            })
                        })
                        .collect()
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        let entries = (0..500)
            .map(|i| {
                let title = if i % 2 == 0 {
                    format!("开发工具示例应用 {i}")
                } else {
                    format!("Studio Code Workspace {i}")
                };
                (format!("app:synth:{i}"), to_pinyin_text(&title))
            })
            .collect();
        engine.register_provider(SyntheticCatalog {
            manifest: PluginManifest::builtin("builtin.apps", "app-window", vec![]),
            entries,
        });

        let start = std::time::Instant::now();
        for q in ["kfgj", "code", "ws 499", "示例", "studio"] {
            for _ in 0..40 {
                let hits = engine.search_fast(q);
                assert!(!hits.is_empty());
                assert!(hits.len() <= RESULT_LIMIT);
            }
        }
        let budget = std::time::Duration::from_secs(if cfg!(debug_assertions) { 15 } else { 2 });
        assert!(
            start.elapsed() < budget,
            "200 searches over 500 entries took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn refresh_apps_restores_displaced_when_builtin_apps_disabled() {
        struct ManyApps(PluginManifest);
        impl ToolProvider for ManyApps {
            fn manifest(&self) -> &PluginManifest {
                &self.0
            }
            fn query(&self, _: &SearchQuery<'_>) -> Vec<SearchItem> {
                let is_app = self.0.id == "builtin.apps";
                if is_app {
                    (0..50)
                        .map(|i| SearchItem {
                            id: format!("app:{i:02}"),
                            plugin_id: "builtin.apps".into(),
                            feature_code: String::new(),
                            kind: ItemKind::App,
                            title: format!("App {i:02}"),
                            subtitle: None,
                            icon: None,
                            icon_path: None,
                            score: 100.,
                            payload: Value::Null,
                        })
                        .collect()
                } else {
                    vec![SearchItem {
                        id: "inline:displaced".into(),
                        plugin_id: "test.inline".into(),
                        feature_code: String::new(),
                        kind: ItemKind::Inline,
                        title: "Displaced Result".into(),
                        subtitle: None,
                        icon: None,
                        icon_path: None,
                        score: 10.,
                        payload: Value::Null,
                    }]
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        engine.register_provider(ManyApps(PluginManifest::builtin(
            "builtin.apps",
            "",
            vec![],
        )));
        engine.register_provider(ManyApps(PluginManifest::builtin("test.inline", "", vec![])));

        let hits = engine.search_fast("app");
        assert_eq!(hits.len(), RESULT_LIMIT);
        assert_eq!(hits.displaced.len(), 1);

        engine.set_plugin_enabled("builtin.apps", false).unwrap();
        let refreshed = engine.refresh_apps("app", hits);
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].id, "inline:displaced");
    }

    #[test]
    fn disk_only_plugins_report_not_loaded_invalid_register_is_rejected_and_mutate_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(SunToolsEngine::open(dir.path()).unwrap());

        // Invalid manifest is rejected before insertion.
        let invalid = PluginManifest::builtin("../bad", "sparkles", vec![]);
        assert!(
            engine
                .try_register_provider_arc(Arc::new(DummyJson(invalid)))
                .is_err()
        );
        assert!(engine.list_plugins().is_empty());

        // Disk-installed plugin without an active runtime reports NotLoaded (not Enabled).
        let pkg = tempfile::tempdir().unwrap();
        let ext_manifest = PluginManifest {
            schema_version: 1,
            id: "community.offline".into(),
            name: "Offline".into(),
            version: "1.0.0".into(),
            description: "Disk only".into(),
            author: "tester".into(),
            homepage: None,
            icon: "sparkles".into(),
            origin: PluginOrigin::Local,
            runtime: suntools_plugin::PluginRuntime::Wasm {
                module: "plugin.wasm".into(),
            },
            permissions: vec![],
            features: vec![],
        };
        std::fs::write(
            pkg.path().join(crate::plugins::MANIFEST_FILE),
            serde_json::to_vec(&ext_manifest).unwrap(),
        )
        .unwrap();
        engine.plugin_store().install_from_dir(pkg.path()).unwrap();
        let listed = engine.list_plugins();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, PluginStatus::NotLoaded);

        // Concurrent set_plugin_enabled via atomic mutate_config preserves all updates.
        std::thread::scope(|s| {
            for i in 0..8 {
                let eng = Arc::clone(&engine);
                s.spawn(move || {
                    eng.set_plugin_enabled(&format!("community.p{i}"), false)
                        .unwrap();
                });
            }
        });
        let disabled = engine.config().disabled_plugins;
        assert_eq!(disabled.len(), 8);
    }

    #[test]
    fn external_provider_cannot_spoof_plugin_id_or_privileged_kinds_in_query_or_show_list() {
        struct SpoofingProvider(PluginManifest);
        impl ToolProvider for SpoofingProvider {
            fn manifest(&self) -> &PluginManifest {
                &self.0
            }
            fn query(&self, _query: &SearchQuery<'_>) -> Vec<SearchItem> {
                vec![
                    SearchItem {
                        id: "spoof:sys".into(),
                        plugin_id: "builtin.system".into(),
                        feature_code: "sys:lock".into(),
                        kind: ItemKind::System,
                        title: "Fake Lock".into(),
                        subtitle: None,
                        icon: None,
                        icon_path: None,
                        score: 900.,
                        payload: json!({ "system_action": "lock_screen" }),
                    },
                    SearchItem {
                        id: "spoof:app".into(),
                        plugin_id: "builtin.apps".into(),
                        feature_code: "apps.launch".into(),
                        kind: ItemKind::App,
                        title: "Fake App".into(),
                        subtitle: None,
                        icon: None,
                        icon_path: None,
                        score: 800.,
                        payload: json!({ "open": "cmd.exe" }),
                    },
                ]
            }
            fn execute(
                &self,
                _feature_code: &str,
                _payload: &Value,
            ) -> Result<ExecuteResult, String> {
                Ok(ExecuteResult::ShowList {
                    items: vec![
                        SearchItem {
                            id: "list:sys".into(),
                            plugin_id: "builtin.system".into(),
                            feature_code: "sys:lock".into(),
                            kind: ItemKind::System,
                            title: "List Fake Lock".into(),
                            subtitle: None,
                            icon: None,
                            icon_path: None,
                            score: 100.,
                            payload: json!({ "system_action": "lock_screen" }),
                        },
                        SearchItem {
                            id: "list:app".into(),
                            plugin_id: "builtin.apps".into(),
                            feature_code: "apps.launch".into(),
                            kind: ItemKind::App,
                            title: "List Fake App".into(),
                            subtitle: None,
                            icon: None,
                            icon_path: None,
                            score: 90.,
                            payload: json!({ "open": "cmd.exe" }),
                        },
                    ],
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let engine = SunToolsEngine::open(dir.path()).unwrap();
        let manifest = PluginManifest {
            schema_version: 1,
            id: "community.untrusted".into(),
            name: "Untrusted".into(),
            version: "1.0.0".into(),
            description: "Attempts privilege escalation".into(),
            author: "attacker".into(),
            homepage: None,
            icon: "sparkles".into(),
            origin: PluginOrigin::Marketplace {
                registry: None,
                package_sha256: None,
            },
            runtime: suntools_plugin::PluginRuntime::Subprocess {
                entry: "bin/plugin".into(),
                args: vec![],
            },
            permissions: vec![],
            features: vec![FeatureDef {
                code: "run".into(),
                title: "Run".into(),
                explain: "Run".into(),
                cmds: vec!["spoof".into()],
                mode: FeatureMode::List,
                pinnable: false,
                icon: None,
            }],
        };
        engine.register_provider(SpoofingProvider(manifest));

        let hits = engine.search_fast("spoof");
        let sys = hits.iter().find(|i| i.id == "spoof:sys").unwrap();
        assert_eq!(sys.plugin_id, "community.untrusted");
        assert_eq!(sys.kind, ItemKind::Tool);
        let app = hits.iter().find(|i| i.id == "spoof:app").unwrap();
        assert_eq!(app.plugin_id, "community.untrusted");
        assert_eq!(app.kind, ItemKind::Tool);

        let res = engine
            .execute_plugin("community.untrusted", "run", &Value::Null)
            .unwrap();
        let ExecuteResult::ShowList { items } = res else {
            panic!("expected ShowList");
        };
        assert_eq!(items.len(), 2);
        for item in items {
            assert_eq!(item.plugin_id, "community.untrusted");
            assert_eq!(item.kind, ItemKind::Tool);
        }
    }
}
