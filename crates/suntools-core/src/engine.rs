use crate::{AppConfig, Database, FrecencyStore};
use anyhow::Result;
use regex::Regex;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use suntools_plugin::{
    CmdMatcher, FuzzyScorer, ItemKind, PinyinText, PluginRegistry, SearchItem, SmartMatchKind,
    ToolProvider, detect_smart_kind, to_pinyin_text,
};

struct IndexedFeature {
    plugin_id: String,
    feature_code: String,
    title: String,
    explain: String,
    icon: String,
    title_py: PinyinText,
    explain_py: PinyinText,
    keywords_py: Vec<PinyinText>,
    regexes: Vec<(String, Regex, usize)>,
}

/// Central launcher engine aggregating manifests, dynamic providers, smart matchers, and frecency.
pub struct SunToolsEngine {
    db: Database,
    config: RwLock<AppConfig>,
    frecency: Arc<FrecencyStore>,
    registry: RwLock<PluginRegistry>,
    indexed_features: RwLock<Vec<IndexedFeature>>,
}

impl SunToolsEngine {
    pub fn new(db: Database) -> Result<Self> {
        let config = AppConfig::load(&db);
        let frecency = Arc::new(FrecencyStore::load(db.clone())?);
        Ok(Self {
            db,
            config: RwLock::new(config),
            frecency,
            registry: RwLock::new(PluginRegistry::new()),
            indexed_features: RwLock::new(Vec::new()),
        })
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn config(&self) -> AppConfig {
        self.config.read().unwrap().clone()
    }

    pub fn update_config(&self, next: AppConfig) -> Result<()> {
        next.save(&self.db)?;
        *self.config.write().unwrap() = next;
        Ok(())
    }

    pub fn record_use(&self, item_id: &str) {
        self.frecency.record_use(item_id);
    }

    pub fn top_frecency_ids(&self, limit: usize) -> Vec<String> {
        self.frecency.top_home_ids(limit)
    }

    pub fn feature_item_by_id(&self, id: &str) -> Option<SearchItem> {
        let features = self.indexed_features.read().unwrap();
        for f in features.iter() {
            let fid = format!("feat:{}:{}", f.plugin_id, f.feature_code);
            if fid == id {
                return Some(SearchItem {
                    id: fid,
                    plugin_id: f.plugin_id.clone(),
                    feature_code: f.feature_code.clone(),
                    kind: ItemKind::Tool,
                    title: f.title.clone(),
                    subtitle: Some(f.explain.clone()),
                    icon: Some(f.icon.clone()),
                    icon_path: None,
                    score: 0.0,
                    inline_result: None,
                    payload: json!({}),
                });
            }
        }
        None
    }

    pub fn register_provider<P: ToolProvider + 'static>(&self, provider: P) {
        self.register_provider_arc(Arc::new(provider));
    }

    pub fn register_provider_arc(&self, provider: Arc<dyn ToolProvider>) {
        let manifest = provider.manifest().clone();
        self.registry.write().unwrap().register_arc(provider);

        let mut indexed = self.indexed_features.write().unwrap();
        for feat in manifest.features {
            let mut keywords_py = Vec::new();
            let mut regexes = Vec::new();
            for cmd in feat.cmds {
                match cmd {
                    CmdMatcher::Keyword { value } => keywords_py.push(to_pinyin_text(&value)),
                    CmdMatcher::Regex {
                        label,
                        pattern,
                        min_len,
                    } => {
                        if let Ok(re) = Regex::new(&pattern) {
                            regexes.push((label, re, min_len.unwrap_or(1)));
                        }
                    }
                    CmdMatcher::Over { .. } | CmdMatcher::Files { .. } => {}
                }
            }
            indexed.push(IndexedFeature {
                plugin_id: manifest.id.clone(),
                feature_code: feat.code,
                title_py: to_pinyin_text(&feat.title),
                explain_py: to_pinyin_text(&feat.explain),
                title: feat.title,
                explain: feat.explain,
                icon: manifest.icon.clone(),
                keywords_py,
                regexes,
            });
        }
    }

    /// Executes fast synchronous/in-memory queries (manifest tools, apps, calculator, smart match).
    pub fn search_fast(&self, input: &str, cancel: &AtomicBool) -> Vec<SearchItem> {
        let trimmed = input.trim();
        let mut results = Vec::new();

        if trimmed.is_empty() {
            return self.default_home_items();
        }

        let mut scorer = FuzzyScorer::new();
        let smart_kinds = detect_smart_kind(trimmed);

        // 1. Smart recommendations from detected structured inputs.
        for kind in &smart_kinds {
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
                        inline_result: None,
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
                        inline_result: None,
                        payload: json!({ "tab": "jwt", "input": trimmed }),
                    });
                }
                SmartMatchKind::Url => {
                    results.push(SearchItem {
                        id: format!("smart:url:{trimmed}"),
                        plugin_id: "builtin.inline".into(),
                        feature_code: "url.open".into(),
                        kind: ItemKind::System,
                        title: "在浏览器中打开链接".into(),
                        subtitle: Some(trimmed.to_string()),
                        icon: Some("globe".into()),
                        icon_path: None,
                        score: 2000.0,
                        inline_result: None,
                        payload: json!({ "open": trimmed }),
                    });
                }
                SmartMatchKind::HexColor
                | SmartMatchKind::TimestampSeconds(_)
                | SmartMatchKind::TimestampMillis(_) => {
                    // Handled inline by ColorToolProvider / TimestampProvider with rich conversions.
                }
            }
        }

        // 2. Match static manifest features (tools with keyword / pinyin / regex matchers).
        {
            let features = self.indexed_features.read().unwrap();
            for feat in features.iter() {
                if cancel.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                // Skip container-only providers whose items come exclusively from `query()`.
                if matches!(
                    feat.plugin_id.as_str(),
                    "builtin.apps"
                        | "builtin.calculator"
                        | "builtin.system"
                        | "builtin.generator"
                        | "builtin.color"
                        | "builtin.qr"
                ) {
                    continue;
                }

                let mut best: Option<f64> = None;
                let mut matched_label: Option<String> = None;

                // Regex trigger
                if trimmed.len() <= 4096 {
                    for (label, re, min_len) in &feat.regexes {
                        if trimmed.len() >= *min_len && re.is_match(trimmed) {
                            best = Some(1900.0);
                            matched_label = Some(label.clone());
                            break;
                        }
                    }
                }

                // Keyword / pinyin match (skip fuzzy matching against giant pasted JSON blobs).
                if trimmed.len() <= 128 {
                    if let Some(s) = scorer.score_pinyin(trimmed, &feat.title_py) {
                        best = Some(best.map_or(s + 40.0, |b| b.max(s + 40.0)));
                    }
                    if let Some(s) = scorer.score_pinyin(trimmed, &feat.explain_py) {
                        best = Some(best.map_or(s * 0.75, |b| b.max(s * 0.75)));
                    }
                    for kw in &feat.keywords_py {
                        if let Some(s) = scorer.score_pinyin(trimmed, kw) {
                            best = Some(best.map_or(s + 20.0, |b| b.max(s + 20.0)));
                        }
                    }
                }

                if let Some(base_score) = best {
                    let id = format!("feat:{}:{}", feat.plugin_id, feat.feature_code);
                    let kind = if matched_label.is_some() {
                        ItemKind::SmartTool
                    } else {
                        ItemKind::Tool
                    };
                    results.push(SearchItem {
                        score: base_score + self.frecency.bonus(&id),
                        id,
                        plugin_id: feat.plugin_id.clone(),
                        feature_code: feat.feature_code.clone(),
                        kind,
                        title: matched_label.unwrap_or_else(|| feat.title.clone()),
                        subtitle: Some(feat.explain.clone()),
                        icon: Some(feat.icon.clone()),
                        icon_path: None,
                        inline_result: None,
                        payload: json!({ "query": trimmed }),
                    });
                }
            }
        }

        // 3. Query fast dynamic providers (apps, calculator, timestamp, system commands).
        let providers: Vec<Arc<dyn ToolProvider>> = self
            .registry
            .read()
            .unwrap()
            .providers()
            .iter()
            .filter(|p| !p.is_async_io())
            .cloned()
            .collect();

        for provider in providers {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            for mut item in provider.query(trimmed, cancel) {
                item.score += self.frecency.bonus(&item.id);
                results.push(item);
            }
        }

        dedup_and_sort(&mut results, 40);
        results
    }

    /// Executes slower I/O-bound providers (such as file search) on a debounced worker thread.
    pub fn search_async_io(&self, input: &str, cancel: &AtomicBool) -> Vec<SearchItem> {
        let trimmed = input.trim();
        self.search_io_pass(trimmed, cancel, false)
    }

    pub fn search_io_pass(
        &self,
        trimmed: &str,
        cancel: &AtomicBool,
        preview: bool,
    ) -> Vec<SearchItem> {
        if trimmed.len() < 2 || trimmed.len() > 256 || trimmed.starts_with('{') {
            return Vec::new();
        }
        let providers: Vec<Arc<dyn ToolProvider>> = self
            .registry
            .read()
            .unwrap()
            .providers()
            .iter()
            .filter(|p| p.is_async_io())
            .cloned()
            .collect();

        let mut results = Vec::new();
        for provider in providers {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let hits = if preview {
                provider.query_preview(trimmed, cancel)
            } else {
                provider.query(trimmed, cancel)
            };
            for mut item in hits {
                item.score += self.frecency.bonus(&item.id) * 0.5;
                results.push(item);
            }
        }
        dedup_and_sort(&mut results, 20);
        results
    }

    /// Returns pinned/frequently used tools shown when the search input is empty.
    pub fn default_home_items(&self) -> Vec<SearchItem> {
        let features = self.indexed_features.read().unwrap();
        let mut items: Vec<SearchItem> = features
            .iter()
            .filter(|f| {
                matches!(
                    f.plugin_id.as_str(),
                    "builtin.json"
                        | "builtin.screenshot"
                        | "builtin.crypto"
                        | "builtin.files"
                        | "builtin.timestamp"
                )
            })
            .enumerate()
            .map(|(idx, f)| {
                let id = format!("feat:{}:{}", f.plugin_id, f.feature_code);
                SearchItem {
                    score: 100.0 - (idx as f64) + self.frecency.bonus(&id),
                    id,
                    plugin_id: f.plugin_id.clone(),
                    feature_code: f.feature_code.clone(),
                    kind: ItemKind::Tool,
                    title: f.title.clone(),
                    subtitle: Some(f.explain.clone()),
                    icon: Some(f.icon.clone()),
                    icon_path: None,
                    inline_result: None,
                    payload: json!({}),
                }
            })
            .collect();
        dedup_and_sort(&mut items, 12);
        items
    }
}

fn dedup_and_sort(items: &mut Vec<SearchItem>, limit: usize) {
    items.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.title.cmp(&b.title))
    });
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    items.retain(|it| seen.insert(it.id.clone()));
    items.truncate(limit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use suntools_plugin::{FeatureDef, PluginManifest};

    struct DummyJson(PluginManifest);
    impl ToolProvider for DummyJson {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
    }

    #[test]
    fn engine_matches_smart_json_and_pinyin() {
        let db = Database::open_in_memory().unwrap();
        let engine = SunToolsEngine::new(db).unwrap();
        engine.register_provider(DummyJson(PluginManifest {
            id: "builtin.json".into(),
            name: "JSON 工具".into(),
            version: "0.1.0".into(),
            description: "格式化与查看 JSON".into(),
            icon: "braces".into(),
            permissions: vec![],
            features: vec![FeatureDef {
                code: "json.format".into(),
                title: "JSON 格式化".into(),
                explain: "格式化、压缩与实时校验".into(),
                cmds: vec![CmdMatcher::Keyword {
                    value: "json".into(),
                }],
            }],
        }));

        let cancel = AtomicBool::new(false);
        let hits = engine.search_fast(r#"{"hello":"world"}"#, &cancel);
        assert_eq!(hits[0].plugin_id, "builtin.json");
        assert_eq!(hits[0].kind, ItemKind::SmartTool);

        let py_hits = engine.search_fast("gsh", &cancel);
        assert!(py_hits.iter().any(|h| h.plugin_id == "builtin.json"));
    }
}
