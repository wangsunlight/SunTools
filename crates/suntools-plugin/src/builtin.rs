//! Stable entry points shared by manifests, launcher pins, CLI flags, and single-instance IPC.
//! Dynamic results (for example a QR image) are not entry points.
use crate::{FeatureDef, FeatureMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolRoute {
    Json,
    Screenshot,
    Timestamp,
    Cron,
    Qr,
    Password,
    Ip,
    Curl,
    Crypto,
    Hash,
    Cipher,
    Jwt,
    Base64,
    Url,
    Html,
    Unicode,
    Hex,
}

pub struct ToolSpec {
    pub route: ToolRoute,
    pub key: &'static str,
    pub plugin: &'static str,
    pub code: &'static str,
    pub icon: &'static str,
    pub pinnable: bool,
    pub cli_names: &'static [&'static str],
    pub ipc_byte: Option<u8>,
    title: &'static str,
    explain: &'static str,
    aliases: &'static [&'static str],
}

impl ToolSpec {
    pub fn feature_id(&self) -> String {
        format!("feat:{}:{}", self.plugin, self.code)
    }

    pub fn pin(&self) -> String {
        format!("tool:{}", self.key)
    }
}

pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        route: ToolRoute::Json,
        key: "json",
        plugin: "builtin.json",
        code: "json.format",
        icon: "braces",
        pinnable: true,
        cli_names: &["json"],
        ipc_byte: Some(b'j'),
        title: "JSON 格式化",
        explain: "格式化、压缩与校验",
        aliases: &["format", "格式化"],
    },
    ToolSpec {
        route: ToolRoute::Screenshot,
        key: "screenshot",
        plugin: "builtin.screenshot",
        code: "screenshot.capture",
        icon: "scissors",
        pinnable: true,
        cli_names: &[],
        ipc_byte: None,
        title: "屏幕截图",
        explain: "框选、标注与贴图",
        aliases: &["ss", "snip", "capture", "截图", "截屏", "贴图"],
    },
    ToolSpec {
        route: ToolRoute::Timestamp,
        key: "timestamp",
        plugin: "builtin.timestamp",
        code: "timestamp.main",
        icon: "clock",
        pinnable: true,
        cli_names: &["timestamp", "ts"],
        ipc_byte: Some(b't'),
        title: "时间戳转换",
        explain: "秒 / 毫秒与日期互转",
        aliases: &["ts", "time", "now", "时间", "时间戳"],
    },
    ToolSpec {
        route: ToolRoute::Cron,
        key: "cron",
        plugin: "builtin.cron",
        code: "cron.main",
        icon: "calendar-clock",
        pinnable: true,
        cli_names: &["cron", "crontab"],
        ipc_byte: Some(b'n'),
        title: "Cron 表达式",
        explain: "解析、生成与未来触发时间预览",
        aliases: &[
            "crontab",
            "定时",
            "定时任务",
            "计划任务",
            "表达式",
            "quartz",
        ],
    },
    ToolSpec {
        route: ToolRoute::Ip,
        key: "ip",
        plugin: "builtin.ip",
        code: "ip.lookup",
        icon: "globe",
        pinnable: true,
        cli_names: &["ip"],
        ipc_byte: Some(b'i'),
        title: "IP 地址查询",
        explain: "查询 IPv4 / IPv6 归属地和运营商",
        aliases: &["ip查询", "ip地址", "归属地", "运营商", "ipv4", "ipv6"],
    },
    ToolSpec {
        route: ToolRoute::Curl,
        key: "curl",
        plugin: "builtin.curl",
        code: "curl.request",
        icon: "send",
        pinnable: true,
        cli_names: &["curl", "http"],
        ipc_byte: Some(b'r'),
        title: "cURL 请求",
        explain: "轻量 HTTP 请求与 cURL 命令导入导出",
        aliases: &[
            "http",
            "api",
            "request",
            "fetch",
            "请求",
            "接口",
            "接口调试",
            "发请求",
        ],
    },
    ToolSpec {
        route: ToolRoute::Crypto,
        key: "crypto",
        plugin: "builtin.crypto",
        code: "crypto.main",
        icon: "key-round",
        pinnable: true,
        cli_names: &["crypto"],
        ipc_byte: Some(b'e'),
        title: "加解密",
        explain: "编码、哈希、AES、JWT",
        aliases: &["encode", "decode", "编码", "解码", "编解码"],
    },
    ToolSpec {
        route: ToolRoute::Qr,
        key: "qr",
        plugin: "builtin.qr",
        code: "qr.generate",
        icon: "qr-code",
        pinnable: true,
        cli_names: &["qr", "qrcode"],
        ipc_byte: Some(b'q'),
        title: "二维码",
        explain: "生成二维码、解析图片",
        aliases: &[
            "qrcode",
            "二维码",
            "二维码生成",
            "ewm",
            "扫码",
            "扫描二维码",
            "二维码解析",
            "二维码图片解析",
            "二维码识别",
            "识别二维码",
            "图片解析",
            "qrscan",
        ],
    },
    ToolSpec {
        route: ToolRoute::Password,
        key: "password",
        plugin: "builtin.password",
        code: "password.generate",
        icon: "dices",
        pinnable: false,
        cli_names: &["password", "pwd"],
        ipc_byte: Some(b'p'),
        title: "密码生成",
        explain: "自定义长度与字符类型",
        aliases: &[
            "密码",
            "随机密码",
            "密码生成器",
            "生成密码",
            "mima",
            "pwd",
            "pass",
        ],
    },
    ToolSpec {
        route: ToolRoute::Hash,
        key: "hash",
        plugin: "builtin.crypto",
        code: "crypto.hash",
        icon: "key-round",
        pinnable: false,
        cli_names: &["hash"],
        ipc_byte: Some(b'h'),
        title: "哈希与文件校验",
        explain: "MD5、SHA、SM3、CRC32",
        aliases: &[
            "md5", "sha", "sha1", "sha256", "sha512", "sha-1", "sha-256", "sha-512", "crc",
            "crc32", "sm3", "哈希", "摘要", "校验",
        ],
    },
    ToolSpec {
        route: ToolRoute::Cipher,
        key: "cipher",
        plugin: "builtin.crypto",
        code: "crypto.cipher",
        icon: "key-round",
        pinnable: false,
        cli_names: &["cipher"],
        ipc_byte: Some(b'c'),
        title: "对称加解密",
        explain: "AES、SM4",
        aliases: &["aes", "sm4", "加密", "解密", "对称"],
    },
    ToolSpec {
        route: ToolRoute::Jwt,
        key: "jwt",
        plugin: "builtin.crypto",
        code: "crypto.jwt",
        icon: "key-round",
        pinnable: false,
        cli_names: &["jwt"],
        ipc_byte: Some(b'w'),
        title: "JWT 解析",
        explain: "查看 Header、Payload 和有效期",
        aliases: &["token"],
    },
    ToolSpec {
        route: ToolRoute::Base64,
        key: "base64",
        plugin: "builtin.crypto",
        code: "crypto.base64",
        icon: "key-round",
        pinnable: false,
        cli_names: &[],
        ipc_byte: None,
        title: "Base64 编解码",
        explain: "文本与 Base64 互转",
        aliases: &["b64"],
    },
    ToolSpec {
        route: ToolRoute::Url,
        key: "url",
        plugin: "builtin.crypto",
        code: "crypto.url",
        icon: "key-round",
        pinnable: false,
        cli_names: &[],
        ipc_byte: None,
        title: "URL 编解码",
        explain: "网址与百分号编码互转",
        aliases: &["urlencode", "urldecode"],
    },
    ToolSpec {
        route: ToolRoute::Html,
        key: "html",
        plugin: "builtin.crypto",
        code: "crypto.html",
        icon: "key-round",
        pinnable: false,
        cli_names: &[],
        ipc_byte: None,
        title: "HTML 编解码",
        explain: "HTML 实体转义与还原",
        aliases: &["htmlencode"],
    },
    ToolSpec {
        route: ToolRoute::Unicode,
        key: "unicode",
        plugin: "builtin.crypto",
        code: "crypto.unicode",
        icon: "key-round",
        pinnable: false,
        cli_names: &[],
        ipc_byte: None,
        title: "Unicode 编解码",
        explain: "Unicode 转义与还原",
        aliases: &["unicodeescape"],
    },
    ToolSpec {
        route: ToolRoute::Hex,
        key: "hex",
        plugin: "builtin.crypto",
        code: "crypto.hex",
        icon: "key-round",
        pinnable: false,
        cli_names: &[],
        ipc_byte: None,
        title: "Hex 编解码",
        explain: "文本与十六进制互转",
        aliases: &["十六进制"],
    },
];

pub fn features(plugin: &str) -> Vec<FeatureDef> {
    TOOLS
        .iter()
        .filter(|t| t.plugin == plugin)
        .map(|t| FeatureDef {
            code: t.code.into(),
            title: t.title.into(),
            explain: t.explain.into(),
            cmds: std::iter::once(t.key)
                .chain(t.aliases.iter().copied())
                .map(str::to_owned)
                .collect(),
            mode: FeatureMode::BuiltinView,
            pinnable: t.pinnable,
            icon: Some(t.icon.into()),
        })
        .collect()
}

pub fn entry(plugin: &str, code: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|t| t.plugin == plugin && t.code == code)
}

pub fn by_route(route: ToolRoute) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|t| t.route == route)
}

pub fn by_cli_name(name: &str) -> Option<&'static ToolSpec> {
    let lower = name.to_ascii_lowercase();
    TOOLS
        .iter()
        .find(|t| t.cli_names.iter().any(|alias| *alias == lower))
}

pub fn pinned(key: &str) -> Option<&'static ToolSpec> {
    let short = key.strip_prefix("tool:")?;
    TOOLS.iter().find(|t| t.key == short)
}
