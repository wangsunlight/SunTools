use serde_json::json;
use std::sync::atomic::AtomicBool;
use suntools_platform::SystemAction;
use suntools_plugin::{
    CmdMatcher, FeatureDef, FuzzyScorer, ItemKind, Permission, PinyinText, PluginManifest,
    SearchItem, ToolProvider, to_pinyin_text,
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
                "清空系统回收站",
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
                name: "系统快捷命令".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "锁屏、睡眠、清空回收站、切换深浅色等".into(),
                icon: "terminal".into(),
                permissions: vec![Permission::SystemCommand],
                features: vec![FeatureDef {
                    code: "system.cmd".into(),
                    title: "系统命令".into(),
                    explain: "快速执行系统操作".into(),
                    cmds: vec![CmdMatcher::Keyword {
                        value: "sys".into(),
                    }],
                }],
            },
            commands,
        }
    }
}

impl ToolProvider for SystemCommandProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        let q = input.trim();
        if q.is_empty() || q.len() > 48 {
            return Vec::new();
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
                out.push(SearchItem {
                    id: cmd.id.into(),
                    plugin_id: "builtin.system".into(),
                    feature_code: cmd.id.into(),
                    kind: ItemKind::System,
                    title: cmd.title.into(),
                    subtitle: Some(cmd.subtitle.into()),
                    icon: Some(cmd.icon.into()),
                    icon_path: None,
                    score: score - 30.0,
                    inline_result: None,
                    payload: json!({
                        "system_action": cmd.action,
                        "confirm": cmd.confirm,
                    }),
                });
            }
        }
        out
    }
}
