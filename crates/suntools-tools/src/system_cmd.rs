use serde_json::json;
use suntools_platform::SystemAction;
use suntools_plugin::SearchQuery;
use suntools_plugin::{
    ItemKind, PinyinText, PluginManifest, SearchItem, ToolProvider, to_pinyin_text,
    with_fuzzy_scorer,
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

/// Authoritative secondary-confirmation policy for system commands, matching `suntools-app`.
pub fn requires_confirmation(action: SystemAction) -> bool {
    requires_confirmation_for_os(action, cfg!(target_os = "macos"))
}

fn requires_confirmation_for_os(action: SystemAction, is_macos: bool) -> bool {
    match action {
        SystemAction::Shutdown
        | SystemAction::Restart
        | SystemAction::EmptyTrash
        | SystemAction::Sleep => true,
        SystemAction::ToggleHiddenFiles => is_macos,
        SystemAction::LockScreen | SystemAction::ToggleDarkMode => false,
    }
}

fn is_supported_on_current_os(_action: SystemAction) -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}

impl SystemCommandProvider {
    pub fn new() -> Self {
        let make = |id, title, subtitle, icon, action, kws: &[&str]| CmdDef {
            id,
            title,
            subtitle,
            icon,
            action,
            confirm: requires_confirmation(action),
            title_py: to_pinyin_text(title),
            keywords_py: kws.iter().map(|k| to_pinyin_text(k)).collect(),
        };

        let hidden_subtitle = if cfg!(target_os = "macos") {
            "切换访达隐藏文件可见性并重启访达（需二次确认）"
        } else {
            "切换文件管理器隐藏文件可见性"
        };

        let commands = vec![
            make(
                "sys:lock",
                "锁定屏幕",
                "立即锁屏",
                "lock",
                SystemAction::LockScreen,
                &["lock", "suoping", "sp"],
            ),
            make(
                "sys:sleep",
                "睡眠",
                "让计算机进入睡眠状态（需二次确认）",
                "moon",
                SystemAction::Sleep,
                &["sleep", "shuimian", "xiumian"],
            ),
            make(
                "sys:trash",
                "清空回收站 / 废纸篓",
                "清空系统回收站（需二次确认）",
                "trash-2",
                SystemAction::EmptyTrash,
                &["trash", "recycle", "empty", "清空", "回收站", "废纸篓"],
            ),
            make(
                "sys:dark",
                "切换系统深浅色模式",
                "在浅色与深色主题之间切换",
                "sun-moon",
                SystemAction::ToggleDarkMode,
                &["dark", "light", "theme", "深色", "浅色", "暗黑"],
            ),
            make(
                "sys:hidden",
                "显示 / 隐藏隐藏文件",
                hidden_subtitle,
                "eye",
                SystemAction::ToggleHiddenFiles,
                &["hidden", "dotfiles", "隐藏文件"],
            ),
            make(
                "sys:restart",
                "重新启动",
                "重启计算机（需二次确认）",
                "rotate-cw",
                SystemAction::Restart,
                &["restart", "reboot", "重启"],
            ),
            make(
                "sys:shutdown",
                "关机",
                "关闭计算机（需二次确认）",
                "power",
                SystemAction::Shutdown,
                &["shutdown", "poweroff", "关机"],
            ),
        ]
        .into_iter()
        .filter(|cmd| is_supported_on_current_os(cmd.action))
        .collect();

        Self {
            manifest: PluginManifest::builtin("builtin.system", "terminal", vec![]),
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
        with_fuzzy_scorer(|scorer| {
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
        })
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
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            let lock = p.query(&SearchQuery::new("sys lock"));
            assert!(lock.iter().any(|i| i.id == "sys:lock"));
        } else {
            assert!(p.commands.is_empty());
            assert!(p.query(&SearchQuery::new("sys lock")).is_empty());
        }
    }

    #[test]
    fn confirmed_commands_indicate_confirmation_in_subtitle() {
        let p = SystemCommandProvider::new();
        for cmd in p.commands.iter().filter(|c| c.confirm) {
            assert!(cmd.subtitle.contains("需二次确认"), "{}", cmd.id);
        }
    }

    #[test]
    fn confirmation_policy_matches_platform_rules() {
        for action in [
            SystemAction::Shutdown,
            SystemAction::Restart,
            SystemAction::EmptyTrash,
            SystemAction::Sleep,
        ] {
            assert!(requires_confirmation_for_os(action, false));
            assert!(requires_confirmation_for_os(action, true));
        }
        assert!(!requires_confirmation_for_os(
            SystemAction::ToggleHiddenFiles,
            false
        ));
        assert!(requires_confirmation_for_os(
            SystemAction::ToggleHiddenFiles,
            true
        ));
        for action in [SystemAction::LockScreen, SystemAction::ToggleDarkMode] {
            assert!(!requires_confirmation_for_os(action, false));
            assert!(!requires_confirmation_for_os(action, true));
        }
    }
}
