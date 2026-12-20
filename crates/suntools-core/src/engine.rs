use crate::{AppConfig, FrecencyStore, storage::JsonStore};
use anyhow::Result;
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use suntools_plugin::{
    FuzzyScorer, ItemKind, PinyinText, PluginRegistry, RESULT_LIMIT, SearchItem, SearchQuery,
    SmartMatchKind, ToolProvider, compare_rank, to_pinyin_text,
};

struct IndexedFeature {
    item: SearchItem,
    pin: Option<String>,
    search: Option<FeatureSearch>,
}

impl IndexedFeature {
    fn matches_id(&self, key: &str) -> bool {
        self.item.id == key || self.pin.as_deref() == Some(key)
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

/// Central launcher engine aggregating manifests, dynamic providers, smart matchers, and frecency.
pub struct SunToolsEngine {
    storage: JsonStore,
    config: RwLock<AppConfig>,
    frecency: FrecencyStore,
    registry: RwLock<PluginRegistry>,
    indexed_features: RwLock<Vec<IndexedFeature>>,
}

impl SunToolsEngine {
    pub fn open(data_dir: &Path) -> Result<Self> {
        let storage = JsonStore::open(data_dir)?;
        let config = AppConfig::load(&storage);
        let frecency = FrecencyStore::load(storage.clone())?;
        Ok(Self {
            storage,
            config: RwLock::new(config),
            frecency,
            registry: RwLock::new(PluginRegistry::new()),
            indexed_features: RwLock::new(Vec::new()),
        })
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
        *current = next;
        Ok(())
    }

    pub fn record_use(&self, item_id: &str) {
        self.frecency.record_use(item_id);
    }

    /// Read only the fields needed for this frame. The callback holds a read lock.
    pub fn with_config<T>(&self, f: impl FnOnce(&AppConfig) -> T) -> T {
        f(&read_lock(&self.config))
    }

    pub fn feature_item_by_id(&self, id: &str) -> Option<SearchItem> {
        read_lock(&self.indexed_features)
            .iter()
            .find(|f| f.matches_id(id))
            .map(|f| f.item.clone())
    }

    pub fn has_feature(&self, id: &str) -> bool {
        read_lock(&self.indexed_features)
            .iter()
            .any(|f| f.matches_id(id))
    }

    pub fn register_provider<P: ToolProvider + 'static>(&self, provider: P) {
        self.register_provider_arc(Arc::new(provider));
    }

    pub fn register_provider_arc(&self, provider: Arc<dyn ToolProvider>) {
        let match_in_search = provider.match_manifest_in_search();
        let manifest = provider.manifest();
        let mut indexed = write_lock(&self.indexed_features);
        indexed.retain(|f| f.item.plugin_id != manifest.id);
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
            indexed.push(IndexedFeature {
                pin: suntools_plugin::builtin::entry(&manifest.id, &feat.code)
                    .map(|spec| spec.pin()),
                item: SearchItem {
                    id: format!("feat:{}:{}", manifest.id, feat.code),
                    plugin_id: manifest.id.clone(),
                    feature_code: feat.code.clone(),
                    kind: ItemKind::Tool,
                    title: feat.title.clone(),
                    subtitle: Some(feat.explain.clone()),
                    icon: Some(manifest.icon.clone()),
                    icon_path: None,
                    score: 0.,
                    payload: serde_json::Value::Null,
                },
                search,
            });
        }
        drop(indexed);
        write_lock(&self.registry).register_arc(provider);
    }

    /// Executes fast synchronous/in-memory queries (manifest tools, apps, calculator, smart match).
    pub fn search_fast(&self, input: &str) -> SearchResults {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return SearchResults::default();
        }
        let mut results = Vec::new();

        let bonus = self.frecency.bonuses();
        let mut query = SearchQuery::new(trimmed);
        if !query.is_url() {
            query.bonus = &bonus;
        }

        // 1. Smart recommendations from detected structured inputs.
        if let Some(kind) = &query.kind {
            match kind {
                SmartMatchKind::Json => {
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
                SmartMatchKind::Jwt => {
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
            }
        }

        let static_start = results.len();
        // Skip the entire fuzzy pass for large pasted inputs.
        if trimmed.len() <= 128 {
            let mut scorer = FuzzyScorer::new();
            for feat in read_lock(&self.indexed_features).iter() {
                if let Some(search) = &feat.search
                    && let Some(score) = search.score(trimmed, &mut scorer)
                {
                    let mut item = feat.item.clone();
                    item.score = score;
                    if item.plugin_id == "builtin.qr" {
                        item.payload = json!({ "query": trimmed });
                    }
                    results.push(item);
                }
            }
        }

        // 3. Query fast dynamic providers (apps, calculator, timestamp, system commands).
        let providers = read_lock(&self.registry).providers().to_vec();

        for item in &mut results[static_start..] {
            item.score += bonus(&item.id);
        }
        for provider in providers {
            results.extend(query_provider(provider.as_ref(), &query));
        }
        rank(results, query.kind)
    }

    pub fn refresh_apps(&self, input: &str, mut previous: SearchResults) -> SearchResults {
        let apps = read_lock(&self.registry)
            .providers()
            .iter()
            .find(|p| p.manifest().id == "builtin.apps")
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

fn query_provider(provider: &dyn ToolProvider, query: &SearchQuery<'_>) -> Vec<SearchItem> {
    let mut rows = provider.query(query);
    for item in &mut rows {
        item.score += (query.bonus)(&item.id);
    }
    rows
}

fn rank(mut candidates: Vec<SearchItem>, kind: Option<SmartMatchKind>) -> SearchResults {
    candidates.sort_by(|a, b| compare_rank((a.score, &a.title, &a.id), (b.score, &b.title, &b.id)));
    let mut seen = std::collections::HashSet::with_capacity(candidates.len().min(RESULT_LIMIT));
    let mut candidates = candidates.into_iter();
    let items = candidates
        .by_ref()
        .filter(|it| seen.insert(it.id.clone()))
        .take(RESULT_LIMIT)
        .collect();
    let displaced = candidates
        .by_ref()
        .filter(|it| it.kind != ItemKind::App)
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use suntools_plugin::{FeatureDef, PluginManifest};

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
        engine.register_provider(DummyJson(PluginManifest {
            id: "builtin.json".into(),
            icon: "braces".into(),
            features: vec![FeatureDef {
                code: "json.format".into(),
                title: "JSON 格式化".into(),
                explain: "格式化、压缩与实时校验".into(),
                cmds: vec!["json".into()],
            }],
        }));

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
                    payload: serde_json::Value::Null,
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
                PluginManifest {
                    id: id.into(),
                    icon: String::new(),
                    features: vec![],
                },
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
        let mk_manifest = |title: &str| PluginManifest {
            id: "builtin.color".into(),
            icon: "palette".into(),
            features: vec![FeatureDef {
                code: "color.convert".into(),
                title: title.into(),
                explain: "HEX/RGB".into(),
                cmds: vec!["color".into()],
            }],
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
}
