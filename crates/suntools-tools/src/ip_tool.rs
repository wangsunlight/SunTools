//! Search and clipboard recognition are local. Only an explicit lookup can use the network.
use reqwest::{StatusCode, blocking::Client};
use serde::Deserialize;
use std::{io::Read, net::IpAddr, time::Duration};
use suntools_plugin::SearchQuery;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, ToolProvider};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IpSource {
    #[default]
    Cip,
    IpWho,
}

impl IpSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cip => "cip.cc",
            Self::IpWho => "ipwho.is",
        }
    }

    pub fn for_ip(self, ip: IpAddr) -> Self {
        if ip.to_canonical().is_ipv6() {
            Self::IpWho
        } else {
            self
        }
    }
}

/// Used only after special-use addresses have been handled locally.
pub fn online_hint(ip: IpAddr) -> &'static str {
    match IpSource::default().for_ip(ip) {
        IpSource::Cip => "通过 cip.cc 查询，失败后改用 ipwho.is",
        IpSource::IpWho => "通过 ipwho.is 查询 IPv6 归属地和运营商",
    }
}

pub struct IpProvider(PluginManifest);

impl Default for IpProvider {
    fn default() -> Self {
        Self(PluginManifest::builtin(
            "builtin.ip",
            "globe",
            suntools_plugin::builtin::features("builtin.ip"),
        ))
    }
}

fn parse_ip_input(raw: &str) -> Option<(IpAddr, &str)> {
    let raw = raw.trim();
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Some((ip, raw));
    }
    // Support bracketed IPv6 (`[2606:4700:4700::1111]`) and IPv6 zone IDs (`fe80::1%eth0`).
    let inner = match (raw.starts_with('['), raw.ends_with(']')) {
        (true, true) => &raw[1..raw.len() - 1],
        (false, false) => raw,
        _ => return None,
    };
    let addr_part = match inner.split_once('%') {
        Some((addr, zone)) => {
            if zone.is_empty()
                || !zone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return None;
            }
            addr
        }
        None => inner,
    };
    let v6 = addr_part.parse::<std::net::Ipv6Addr>().ok()?;
    Some((IpAddr::V6(v6), addr_part))
}

impl ToolProvider for IpProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let input = query.text;
        if input.len() > 80 || !input.bytes().any(|b| b == b'.' || b == b':') {
            return Vec::new();
        }
        let raw = crate::command_argument(input, &["ip"]).unwrap_or(input);
        let Some((ip, canonical_input)) = parse_ip_input(raw) else {
            return Vec::new();
        };
        let (title, subtitle) = match special_use(ip) {
            Some(kind) => (kind, "本地识别 · 查看地址类型"),
            None => ("查询 IP 归属地和运营商", online_hint(ip)),
        };
        vec![SearchItem {
            // Usage and home pins must never contain the address.
            id: "feat:builtin.ip:ip.lookup".into(),
            plugin_id: self.0.id.clone(),
            feature_code: "ip.lookup".into(),
            kind: ItemKind::SmartTool,
            title: title.into(),
            subtitle: Some(subtitle.into()),
            icon: Some(self.0.icon.clone()),
            icon_path: None,
            score: 2550.0,
            payload: serde_json::json!({ "input": canonical_input }),
        }]
    }
}

/// Keep private and special-use ranges local, including IPv4 mapped into IPv6.
/// Based on the IANA IPv4 and IPv6 special-purpose address registries.
pub fn special_use(ip: IpAddr) -> Option<&'static str> {
    let ip = ip.to_canonical();
    if ip.is_unspecified() {
        return Some("未指定地址");
    }
    if ip.is_loopback() {
        return Some("本机回环地址");
    }
    if ip.is_multicast() {
        return Some("组播地址");
    }
    match ip {
        IpAddr::V4(v4) if v4.is_private() => Some("局域网私有地址"),
        IpAddr::V4(v4) if v4.is_link_local() => Some("链路本地地址"),
        IpAddr::V4(v4) if v4.is_documentation() => Some("文档示例地址"),
        IpAddr::V4(v4) if v4.is_broadcast() => Some("广播地址"),
        IpAddr::V4(v4) => match v4.octets() {
            [100, 64..=127, ..] => Some("运营商共享地址（CGNAT）"),
            [198, 18..=19, ..] => Some("基准测试地址"),
            [192, 0, 0, 9 | 10] => None,
            [0 | 240.., ..] | [192, 0, 0, _] | [192, 88, 99, _] => Some("保留地址"),
            _ => None,
        },
        IpAddr::V6(v6) if v6.is_unique_local() => Some("唯一本地地址"),
        IpAddr::V6(v6) if v6.is_unicast_link_local() => Some("链路本地地址"),
        IpAddr::V6(v6) => match v6.segments() {
            [0x2001, 0xdb8, ..] | [0x3fff, 0..=0xfff, ..] => Some("文档示例地址"),
            [0x2001, 2, 0, ..] => Some("基准测试地址"),
            [0x2001, 1, 0, 0, 0, 0, 0, 1..=3]
            | [0x2001, 3 | 0x20..=0x3f, ..]
            | [0x2001, 4, 0x112, ..] => None,
            [0x2001, 0..=0x1ff, ..] | [0x2002, ..] => Some("协议专用地址"),
            [0x2000..=0x3fff, ..] => None,
            _ => Some("保留或专用地址"),
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum IpDetails {
    Special(&'static str),
    Cip {
        location: String,
        isp: String,
        data_two: String,
        data_three: String,
    },
    IpWho {
        location: String,
        isp: String,
        organization: String,
        asn: Option<u32>,
    },
}

#[derive(Deserialize)]
struct Response {
    success: bool,
    ip: Option<IpAddr>,
    message: Option<String>,
    country: Option<String>,
    region: Option<String>,
    city: Option<String>,
    connection: Option<Connection>,
}

#[derive(Default, Deserialize)]
struct Connection {
    isp: Option<String>,
    org: Option<String>,
    asn: Option<u32>,
}

const INVALID_RESPONSE: &str = "查询服务返回的数据异常，请稍后重试";
const RATE_LIMIT: &str = "已达到查询限额，请稍后再试";
const NETWORK_ERROR: &str = "无法连接查询服务，请检查网络后重试";

fn extract_pre_blocks(html: &str) -> (bool, Vec<&str>) {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut found_tag = false;
    let mut blocks = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<pre") {
        let tag_start = pos + rel;
        let after_pre = tag_start + 4;
        // Require tag boundary so tags such as `<prefix>` are ignored.
        let valid_boundary = bytes
            .get(after_pre)
            .is_some_and(|&b| b == b'>' || b.is_ascii_whitespace());
        if !valid_boundary {
            pos = after_pre;
            continue;
        }
        found_tag = true;
        let Some(gt_rel) = lower[after_pre..].find('>') else {
            break;
        };
        let content_start = after_pre + gt_rel + 1;
        let Some(close_rel) = lower[content_start..].find("</pre>") else {
            break;
        };
        let content_end = content_start + close_rel;
        blocks.push(&html[content_start..content_end]);
        pos = content_end + 6;
    }
    (found_tag, blocks)
}

fn parse_cip_report(ip: IpAddr, report: &str) -> Result<IpDetails, &'static str> {
    let mut address = None;
    let mut location = "";
    let mut isp = "";
    let mut data_two = "";
    let mut data_three = "";
    for line in report.lines() {
        let Some((key, value)) = line.split_once([':', '：']) else {
            continue;
        };
        let value = value.trim();
        let key = key.trim().trim_start_matches('\u{feff}');
        if key.eq_ignore_ascii_case("IP") {
            address = value.parse::<IpAddr>().ok();
        } else {
            match key {
                "地址" => location = value,
                "运营商" => isp = value,
                "数据二" => data_two = value,
                "数据三" => data_three = value,
                _ => {}
            }
        }
    }
    if address != Some(ip) || (location.is_empty() && isp.is_empty()) {
        return Err(INVALID_RESPONSE);
    }
    Ok(IpDetails::Cip {
        location: location.to_owned(),
        isp: isp.to_owned(),
        data_two: data_two.to_owned(),
        data_three: data_three.to_owned(),
    })
}

fn decode_cip(ip: IpAddr, body: &[u8]) -> Result<IpDetails, &'static str> {
    let text = std::str::from_utf8(body).map_err(|_| INVALID_RESPONSE)?;
    // cip.cc serves either a plain-text report (curl UA) or the same report in an HTML <pre>.
    let (has_pre_tag, blocks) = extract_pre_blocks(text);
    if has_pre_tag {
        for block in blocks {
            let decoded = html_escape::decode_html_entities(block);
            if let Ok(details) = parse_cip_report(ip, &decoded) {
                return Ok(details);
            }
        }
        return Err(INVALID_RESPONSE);
    }
    parse_cip_report(ip, text)
}

fn decode_ipwho(ip: IpAddr, body: &[u8]) -> Result<IpDetails, &'static str> {
    let data: Response = serde_json::from_slice(body).map_err(|_| INVALID_RESPONSE)?;
    if !data.success {
        return Err(match data.message.as_deref() {
            Some("Reserved range") => "该地址属于保留网段，没有公网归属地",
            Some("Rate limit exceeded") => RATE_LIMIT,
            _ => "未查到该 IP 的信息，请核对地址或稍后重试",
        });
    }
    if data.ip != Some(ip) {
        return Err(INVALID_RESPONSE);
    }
    let mut parts = Vec::new();
    let region = [data.country, data.region, data.city];
    for value in region.iter().flatten() {
        let part = value.trim();
        if !part.is_empty() && !parts.contains(&part) {
            parts.push(part);
        }
    }
    let connection = data.connection.unwrap_or_default();
    let isp = connection.isp.unwrap_or_default().trim().to_owned();
    let organization = connection.org.unwrap_or_default().trim().to_owned();
    if parts.is_empty() && isp.is_empty() && organization.is_empty() && connection.asn.is_none() {
        return Err("未查到该 IP 的归属地和运营商");
    }
    Ok(IpDetails::IpWho {
        location: parts.join(" · "),
        isp,
        organization,
        asn: connection.asn,
    })
}

// Initialize only after a public lookup is requested. A failed setup can be retried.
fn lookup_client() -> Result<&'static Client, &'static str> {
    static CLIENT: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = Client::builder()
        .user_agent(concat!("SunTools/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| NETWORK_ERROR)?;
    Ok(CLIENT.get_or_init(|| client))
}

/// Blocking request. Run on a worker, never in ToolProvider::query or a render callback.
pub fn lookup(ip: IpAddr, source: IpSource) -> Result<IpDetails, &'static str> {
    if let Some(kind) = special_use(ip) {
        return Ok(IpDetails::Special(kind));
    }
    let ip = ip.to_canonical();
    let source = source.for_ip(ip);
    let url = match source {
        IpSource::Cip => format!("https://cip.cc/{ip}"),
        IpSource::IpWho => format!(
            "https://ipwho.is/{ip}?lang=zh-CN&fields=success,message,ip,country,region,city,connection"
        ),
    };
    let client = lookup_client()?;
    let mut request = client.get(url);
    if source == IpSource::Cip {
        // cip.cc returns a concise plain-text report for curl User-Agent instead of a full HTML page.
        request = request.header(reqwest::header::USER_AGENT, "curl/8.0");
    }
    let response = request.send().map_err(|err| {
        if err.is_timeout() {
            "查询超时，请重试"
        } else {
            NETWORK_ERROR
        }
    })?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::TOO_MANY_REQUESTS => return Err(RATE_LIMIT),
        StatusCode::FORBIDDEN => return Err("查询服务拒绝本次请求，请稍后再试"),
        _ => return Err("查询服务暂时不可用，请稍后重试"),
    }
    const MAX_SIZE: u64 = 64 * 1024;
    let mut body = Vec::new();
    response
        .take(MAX_SIZE + 1)
        .read_to_end(&mut body)
        .map_err(|_| NETWORK_ERROR)?;
    if body.len() as u64 > MAX_SIZE {
        return Err(INVALID_RESPONSE);
    }
    match source {
        IpSource::Cip => decode_cip(ip, &body),
        IpSource::IpWho => decode_ipwho(ip, &body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_require_an_address_and_never_store_it_in_the_id() {
        let provider = IpProvider::default();
        let query = |s| provider.query(&SearchQuery::new(s));
        for s in ["8.8.8.8", "ip  8.8.8.8", "IP 2606:4700:4700::1111"] {
            let items = query(s);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].id, "feat:builtin.ip:ip.lookup");
            assert!(items[0].opens_tool_view());
            let hint = items[0].subtitle.as_deref().unwrap();
            assert!(hint.contains("ipwho.is"));
            assert_eq!(hint.contains("cip.cc"), !s.contains(':'));
            assert_eq!(
                items[0].payload["input"],
                s.split_whitespace().last().unwrap()
            );
        }
        for s in [
            "ip",
            "ip example.com",
            "8.8.8.8:80",
            "ip 999.0.0.1",
            "https://8.8.8.8",
            "ip 8.8.8.8?x=1",
            "ip 8.8.8.8 1.1.1.1",
            "[8.8.8.8]",
            "8.8.8.8%eth0",
            "fe80::1%",
            "[2606:4700:4700::1111]:443",
        ] {
            assert!(query(s).is_empty(), "{s}");
        }

        // Bracketed IPv6 and zone-scoped IPv6 are recognized and normalized for IpView.
        let bracketed = query("[2606:4700:4700::1111]");
        assert_eq!(bracketed.len(), 1);
        assert_eq!(bracketed[0].payload["input"], "2606:4700:4700::1111");

        let zoned = query("fe80::1%eth0");
        assert_eq!(zoned.len(), 1);
        assert_eq!(zoned[0].title, "链路本地地址");
        assert_eq!(zoned[0].payload["input"], "fe80::1");

        let bracketed_zoned = query("ip [fe80::1%12]");
        assert_eq!(bracketed_zoned.len(), 1);
        assert_eq!(bracketed_zoned[0].payload["input"], "fe80::1");
    }

    #[test]
    fn non_public_addresses_stay_local() {
        for s in [
            "0.0.0.0",
            "10.0.0.1",
            "127.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.1.1",
            "203.0.113.4",
            "198.18.9.8",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "2001:db8::1",
            "3fff::1234",
            "::ffff:192.168.2.1",
            "::ffff:127.0.0.1",
        ] {
            let ip = s.parse().unwrap();
            let kind = special_use(ip).unwrap_or_else(|| panic!("{s}"));
            for source in [IpSource::Cip, IpSource::IpWho] {
                assert_eq!(lookup(ip, source), Ok(IpDetails::Special(kind)));
            }
        }
        for s in [
            "100.63.255.255",
            "100.128.0.0",
            "8.8.8.8",
            "::ffff:8.8.8.8",
            "2001:4860:4860::8888",
            "2400:3200::1",
        ] {
            assert_eq!(special_use(s.parse().unwrap()), None, "{s}");
        }
    }

    #[test]
    fn cip_is_default_for_ipv4_and_ipv6_goes_directly_to_ipwho() {
        for addr in ["38.47.118.44", "::ffff:38.47.118.44"] {
            let ip = addr.parse().unwrap();
            assert_eq!(IpSource::default().for_ip(ip), IpSource::Cip);
            assert_eq!(IpSource::IpWho.for_ip(ip), IpSource::IpWho);
        }
        let ip = "2606:4700:4700::1111".parse().unwrap();
        assert_eq!(IpSource::default().for_ip(ip), IpSource::IpWho);
    }

    #[test]
    fn decodes_cip_text_and_html_without_merging_independent_reports() {
        let ip = "38.47.118.44".parse().unwrap();
        let text = "\u{feff}IP\t: 38.47.118.44\r\n地址\t: 美国 加利福尼亚州 洛杉矶\r\n\
                    运营商： AS979_Net\r\n\r\n数据二\t: 洛杉矶 | AS979_Net\r\n\
                    数据三\t: Washington, D.C. | Cogent Communications\r\n\
                    URL\t: http://www.cip.cc/38.47.118.44";
        assert_eq!(
            decode_cip(ip, text.as_bytes()),
            Ok(IpDetails::Cip {
                location: "美国 加利福尼亚州 洛杉矶".into(),
                isp: "AS979_Net".into(),
                data_two: "洛杉矶 | AS979_Net".into(),
                data_three: "Washington, D.C. | Cogent Communications".into(),
            })
        );
        let html = "<html><pre class=\"report\">IP: 38.47.118.44\n地址: 美国\n\
                    运营商: A &amp; B</pre>\n地址: ignored</html>";
        assert_eq!(
            decode_cip(ip, html.as_bytes()),
            Ok(IpDetails::Cip {
                location: "美国".into(),
                isp: "A & B".into(),
                data_two: String::new(),
                data_three: String::new(),
            })
        );
        // Case-insensitive <PRE>, skips unrelated leading <pre>, and ignores <prefix>.
        let multi_pre = "<html><prefix>ignore</prefix><pre>banner</pre>\
                         <PRE class=\"ip\">ip: 38.47.118.44\n地址: 美国\n运营商: ISP</PRE></html>";
        assert_eq!(
            decode_cip(ip, multi_pre.as_bytes()),
            Ok(IpDetails::Cip {
                location: "美国".into(),
                isp: "ISP".into(),
                data_two: String::new(),
                data_three: String::new(),
            })
        );
    }

    #[test]
    fn rejects_mismatched_or_unusable_cip_responses() {
        let ip = "8.8.8.8".parse().unwrap();
        for text in [
            "<html>error</html>",
            "<pre>IP: 8.8.8.8\n地址: 美国",
            "IP: 1.1.1.1\n地址: 美国",
            "地址: 美国",
            "IP: 8.8.8.8\n地址: \n运营商: \n",
        ] {
            assert_eq!(decode_cip(ip, text.as_bytes()), Err(INVALID_RESPONSE));
        }
        assert_eq!(decode_cip(ip, &[0xff]), Err(INVALID_RESPONSE));
    }

    #[test]
    fn decodes_ipwhois_and_keeps_isp_separate_from_as_owner() {
        let ip = "1.1.1.1".parse().unwrap();
        let data = serde_json::json!({
            "success":true, "ip":ip, "country":"中国", "region":"上海市", "city":"上海市",
            "connection":{"isp":"示例运营商", "org":"示例机构", "asn":64500}
        });
        assert_eq!(
            decode_ipwho(ip, data.to_string().as_bytes()),
            Ok(IpDetails::IpWho {
                location: "中国 · 上海市".into(),
                isp: "示例运营商".into(),
                organization: "示例机构".into(),
                asn: Some(64500)
            })
        );
        let partial = br#"{"success":true,"ip":"1.1.1.1","country":"Australia","connection":null}"#;
        assert!(matches!(
            decode_ipwho(ip, partial),
            Ok(IpDetails::IpWho { asn: None, .. })
        ));
        assert!(decode_ipwho("8.8.8.8".parse().unwrap(), partial).is_err());
        assert!(decode_ipwho(ip, br#"{"success":true,"ip":"1.1.1.1"}"#).is_err());
        assert_eq!(
            decode_ipwho(ip, br#"{"success":false,"message":"Rate limit exceeded"}"#),
            Err(RATE_LIMIT)
        );
        assert!(decode_ipwho(ip, br#"{"success":false,"message":"Reserved range"}"#).is_err());
        assert_eq!(decode_ipwho(ip, b"<html>"), Err(INVALID_RESPONSE));
    }

    #[test]
    #[ignore = "Makes two live HTTPS requests to cip.cc"]
    fn live_cip_lookups() {
        for addr in ["38.47.118.44", "223.5.5.5"] {
            let result = lookup(addr.parse().unwrap(), IpSource::Cip).unwrap();
            assert!(
                matches!(&result, IpDetails::Cip { location, isp, .. }
                if !location.is_empty() && !isp.is_empty()),
                "{result:?}"
            );
        }
    }

    #[test]
    #[ignore = "Makes two live HTTPS requests to ipwho.is for public DNS addresses"]
    fn live_public_dns_lookups() {
        for addr in ["8.8.8.8", "2606:4700:4700::1111"] {
            let result = lookup(addr.parse().unwrap(), IpSource::IpWho).unwrap();
            assert!(
                matches!(&result, IpDetails::IpWho { location, isp, .. }
                if !location.is_empty() && !isp.is_empty()),
                "{result:?}"
            );
        }
    }
}
