use serde_json::json;
use suntools_platform::SystemAction;
use suntools_plugin::SearchQuery;
use suntools_plugin::{
    FuzzyScorer, ItemKind, PinyinText, PluginManifest, SearchItem, ToolProvider, to_pinyin_text,
};

struct CmdDef {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    icon: &'static str,
    action: SystemAction,
    confirm: bool,
    title_py: PinyinText,
    keywords_py: Vec<PinyinText>,
}

/// Provides searchable OS-level quick commands (lock, sleep, empty trash, dark mode, etc.).
pub struct SystemCommandProvider {
    manifest: PluginManifest,
    commands: Vec<CmdDef>,
}

impl Default for SystemCommandProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemCommandProvider {
    pub fn new() -> Self {
        let make = |id, title, subtitle, icon, action, confirm, kws: &[&str]| CmdDef {
            id,
            title,
            subtitle,
            icon,
            action,
            confirm,
            title_py: to_pinyin_text(title),
            keywords_py: kws.iter().map(|k| to_pinyin_text(k)).collect(),
        };

        let commands = vec![
            make(
                "sys:lock",
                "锁定屏幕",
                "立即锁屏",
                "lock",
                SystemAction::LockScreen,
                false,
                &["lock", "suoping", "sp"],
            ),
            make(
                "sys:sleep",
                "睡眠",
                "让计算机进入睡眠状态",
                "moon",
                SystemAction::Sleep,
                false,
                &["sleep", "shuimian", "xiumian"],
            ),
            make(
                "sys:trash",
                "清空回收站 / 废纸篓",
                "清空系统回收站（需二次确认）",
                "trash-2",
                SystemAction::EmptyTrash,
                true,
                &["trash", "recycle", "empty", "清空", "回收站", "废纸篓"],
            ),
            make(
                "sys:dark",
                "切换系统深浅色模式",
                "在浅色与深色主题之间切换",
                "sun-moon",
                SystemAction::ToggleDarkMode,
                false,
                &["dark", "light", "theme", "深色", "浅色", "暗黑"],
            ),
            make(
                "sys:hidden",
                "显示 / 隐藏隐藏文件",
                "切换文件管理器隐藏文件可见性",
                "eye",
                SystemAction::ToggleHiddenFiles,
                false,
                &["hidden", "dotfiles", "隐藏文件"],
            ),
            make(
                "sys:restart",
                "重新启动",
                "重启计算机（需二次确认）",
                "rotate-cw",
                SystemAction::Restart,
                true,
                &["restart", "reboot", "重启"],
            ),
            make(
                "sys:shutdown",
                "关机",
                "关闭计算机（需二次确认）",
                "power",
                SystemAction::Shutdown,
                true,
                &["shutdown", "poweroff", "关机"],
            ),
        ];

        Self {
            manifest: PluginManifest {
                id: "builtin.system".into(),
                icon: "terminal".into(),
                features: vec![],
            },
            commands,
        }
    }
}

impl SystemCommandProvider {
    fn item(cmd: &CmdDef, score: f64) -> SearchItem {
        SearchItem {
            id: cmd.id.into(),
            plugin_id: "builtin.system".into(),
            feature_code: cmd.id.into(),
            kind: ItemKind::System,
            title: cmd.title.into(),
            subtitle: Some(cmd.subtitle.into()),
            icon: Some(cmd.icon.into()),
            icon_path: None,
            score,
            payload: json!({
                "system_action": cmd.action,
                "confirm": cmd.confirm,
            }),
        }
    }
}

impl ToolProvider for SystemCommandProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let q = query.text;
        if q.is_empty() || q.len() > 48 {
            return Vec::new();
        }
        // Manifest keyword: `sys` lists all system commands; `sys <filter>` narrows them.
        let mut q = q;
        if let Some(head) = q.get(..3)
            && head.eq_ignore_ascii_case("sys")
        {
            let rest = &q[3..];
            if rest.is_empty() {
                return self
                    .commands
                    .iter()
                    .enumerate()
                    .map(|(i, cmd)| Self::item(cmd, 1500.0 - i as f64))
                    .collect();
            }
            if rest.starts_with(char::is_whitespace) {
                q = rest.trim();
            }
        }
        let mut scorer = FuzzyScorer::new();
        let mut out = Vec::new();
        for cmd in &self.commands {
            let mut best = scorer.score_pinyin(q, &cmd.title_py);
            for kw in &cmd.keywords_py {
                if let Some(s) = scorer.score_pinyin(q, kw) {
                    best = Some(best.map_or(s, |b| b.max(s)));
                }
            }
            if let Some(score) = best {
                out.push(Self::item(cmd, score - 30.0));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sys_keyword_lists_and_filters_commands() {
        let p = SystemCommandProvider::new();
        assert!(!p.match_manifest_in_search());
        assert_eq!(p.query(&SearchQuery::new("sys")).len(), p.commands.len());
        assert_eq!(p.query(&SearchQuery::new("SYS")).len(), p.commands.len());
        let lock = p.query(&SearchQuery::new("sys lock"));
        assert!(lock.iter().any(|i| i.id == "sys:lock"));
    }

    #[test]
    fn confirmed_commands_indicate_confirmation_in_subtitle() {
        let p = SystemCommandProvider::new();
        for cmd in p.commands.iter().filter(|c| c.confirm) {
            assert!(cmd.subtitle.contains("需二次确认"), "{}", cmd.id);
        }
    }
}
