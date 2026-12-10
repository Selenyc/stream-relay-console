//! 脱敏工具与“复制诊断摘要”文本生成（不含密钥、密码、邮箱、节点密钥等敏感信息）。

use crate::aliyun_ssh::AliyunInspect;
use crate::apollo_log::ApolloLogReport;
use crate::local_services::LocalStatus;
use crate::osmium_log::OsmiumLogReport;
use crate::tailscale_monitor::{addr_kind, TailscaleStatus};
use regex::Regex;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::LazyLock;

static EMAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}").expect("email regex"));
static KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(nodekey|discokey|privkey|mkey|nlpub|tskey(?:-[a-z]+)?)[:-][0-9a-zA-Z_-]{8,}").expect("key regex")
});
/// `Authorization` / `Cookie` 的值可含空格和分号：有引号时到引号结束，否则整行移除。
static SECRET_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)((?:authorization|cookie)\\?["']?\s*[:=：]\s*)(?:"(?:\\.|[^"\\\r\n])*"|'(?:\\.|[^'\\\r\n])*'|[^\r\n]+)"#,
    )
    .expect("header regex")
});
static BEARER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer)\s+[A-Za-z0-9._~+/=-]{6,}").expect("bearer regex"));
/// 常见凭据键值：允许键名带前缀（`access_token`、`AccessKeySecret`），
/// 键和值可带 JSON / 转义引号，支持中文键名与全角冒号。
static SECRET_KV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
        (
          (?: [a-z0-9_.-]*
              (?: password | passwd | passphrase | pwd | token | secret | credentials?
                | (?:api|auth|access|private|secret)[_-]?key (?:[_-]?(?:id|secret))?
                | session[_-]?(?:id|key) )
            | 密码 | 口令 | 密钥 | 令牌 )
          \\?["']? \s* [:=：] \s*
        )
        (?: "(?:\\.|[^"\\\r\n])*" | '(?:\\.|[^'\\\r\n])*' | \\"[^"\r\n]*" | \\?["']?[^\s",;]+ )"#,
    )
    .expect("kv regex")
});
static PEM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(-----END [A-Z ]*PRIVATE KEY-----|$)").expect("pem regex")
});
static USER_PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)([A-Z]:\\Users\\)[^\\\s]+").expect("user path regex"));
static PUBLIC_V4_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\b").expect("ipv4 regex")
});
/// IPv6 候选片段（至少两个冒号）；是否真为公网地址由 `mask_v6_run` 解析判定。
static V6_RUN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{0,4}){2,8}(?:\.[0-9]{1,3}){0,3}").expect("ipv6 regex")
});

/// 通用文本脱敏：邮箱、Tailscale 密钥、口令键值、PEM 私钥块、Windows 用户目录名。
pub fn sanitize_text(input: &str) -> String {
    let s = PEM_RE.replace_all(input, "[已移除私钥块]");
    let s = KEY_RE.replace_all(&s, "$1:***");
    let s = EMAIL_RE.replace_all(&s, "***@***");
    let s = SECRET_HEADER_RE.replace_all(&s, "${1}***");
    let s = BEARER_RE.replace_all(&s, "$1 ***");
    let s = SECRET_KV_RE.replace_all(&s, "${1}***");
    let s = USER_PATH_RE.replace_all(&s, "$1***");
    s.into_owned()
}

/// 公网 IP 脱敏（保留前两段，便于判断运营商）；内网/CGNAT/中继 IP 保留。
pub fn mask_public_ipv4(input: &str, keep: &[&str]) -> String {
    PUBLIC_V4_RE
        .replace_all(input, |c: &regex::Captures| {
            let full = &c[0];
            if keep.iter().any(|k| *k == full) {
                return full.to_string();
            }
            let a: u16 = c[1].parse().unwrap_or(0);
            let b: u16 = c[2].parse().unwrap_or(0);
            let private = a == 10
                || a == 127
                || (a == 192 && b == 168)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || a == 0;
            if private { full.to_string() } else { format!("{}.{}.*.*", &c[1], &c[2]) }
        })
        .into_owned()
}

/// 是否为需要脱敏的公网 IPv6：全球单播 2000::/3，以及内嵌公网 IPv4 的映射 / NAT64 地址。
fn is_public_v6(ip: &Ipv6Addr) -> bool {
    let s = ip.segments();
    if (s[0] & 0xe000) == 0x2000 {
        return true;
    }
    let embeds_v4 = s[..6] == [0, 0, 0, 0, 0, 0xffff] || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0];
    let [.., a, b, c, d] = ip.octets();
    embeds_v4 && addr_kind(&IpAddr::from([a, b, c, d])) == "public"
}

/// 处理一段候选文本。整段不是完整地址时（如带 `IPv6:` 前缀或末尾 `:端口`），
/// 从各分组起点寻找最长的公网地址。
fn mask_v6_run(run: &str, keep: &[Ipv6Addr]) -> String {
    if let Ok(ip) = run.parse::<Ipv6Addr>() {
        // addr_kind 能明确识别的 ULA / 链路本地 / 回环等整段保留，不再拆分查找
        if keep.contains(&ip) || addr_kind(&IpAddr::V6(ip)) != "public" {
            return run.to_string();
        }
    }
    let starts = std::iter::once(0).chain(run.match_indices(':').flat_map(|(i, _)| [i, i + 1]));
    for start in starts {
        for end in (start + 2..=run.len()).rev() {
            let Ok(ip) = run[start..end].parse::<Ipv6Addr>() else { continue };
            if keep.contains(&ip) {
                return run.to_string();
            }
            if is_public_v6(&ip) {
                let s = ip.segments();
                return format!("{}{:x}:{:x}:*:*{}", &run[..start], s[0], s[1], &run[end..]);
            }
            break;
        }
    }
    run.to_string()
}

/// 公网 IPv6 脱敏（保留前两组，便于判断运营商）；ULA（含 Tailscale）、链路本地、回环及 `keep` 中的地址保留。
pub fn mask_public_ipv6(input: &str, keep: &[&str]) -> String {
    let keep: Vec<Ipv6Addr> = keep.iter().filter_map(|k| k.parse().ok()).collect();
    V6_RUN_RE.replace_all(input, |c: &regex::Captures| mask_v6_run(&c[0], &keep)).into_owned()
}

static OSMIUM_DEVICE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(as|for)([ \t]+)\d+\b").unwrap()
});
static OSMIUM_SESSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[a-f0-9]{32}\b").unwrap()
});

fn sanitize_osmium(text: &str) -> String {
    let text = sanitize_text(text);
    let text = OSMIUM_DEVICE_RE.replace_all(&text, "$1$2***");
    let text = OSMIUM_SESSION_RE.replace_all(&text, "***");
    // Osmium 候选地址和 STUN 反射地址也经过公网 IP 脱敏，且无中继端点豁免。
    mask_public_ipv4(&mask_public_ipv6(&text, &[]), &[])
}

pub enum EngineLog {
    Apollo(ApolloLogReport),
    Osmium(OsmiumLogReport),
}

fn yes(b: bool) -> &'static str {
    if b { "是" } else { "否" }
}

fn opt<T: std::fmt::Display>(v: &Option<T>) -> String {
    v.as_ref().map(|x| x.to_string()).unwrap_or_else(|| "-".into())
}

/// 组装诊断摘要文本。
pub fn build_summary(
    version: &str,
    relay_endpoint: &str,
    aliyun_host: &str,
    local: &LocalStatus,
    ts: &TailscaleStatus,
    log: &EngineLog,
    aliyun: Option<&AliyunInspect>,
) -> String {
    let mut out = String::new();
    let mut line = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    line(format!("# 远程串流控制台诊断摘要（v{version}，已自动脱敏）"));
    line(String::new());
    line("## 本机服务".into());
    for s in &local.services {
        line(format!("- {}（{}）：状态 {}，启动类型 {}", s.label, s.name, s.state, s.start_type));
    }
    if matches!(log, EngineLog::Apollo(_)) {
        let ports: Vec<String> = local
            .ports
            .iter()
            .map(|p| format!("{}{}", p.port, if p.listening { "✓" } else if local.ports_checked { "✗" } else { "?" }))
            .collect();
        line(format!("- 串流端口监听：{}", ports.join(" ")));
        line(format!(
            "- 虚拟显示器 {}：{}",
            local.virtual_display.name,
            if local.virtual_display.found { local.virtual_display.status.clone() } else { "未找到".into() }
        ));
    } else {
        let r = &local.osmium_runtime;
        line(format!("- ServiceAutoStart {}，ServiceProfile 凭据齐全 {}，进程总数 {} / Session 0 {} / 交互会话 {}",
            opt(&r.service_auto_start), yes(r.service_profile_ready), r.process_count, r.session0_count, r.interactive_count));
    }
    let tasks: Vec<String> = local
        .tasks
        .iter()
        .map(|t| format!("{}{}", t.name, match t.registered { Some(true) => "✓", Some(false) => "✗", None => "?" }))
        .collect();
    line(format!("- 免 UAC 计划任务：{}", tasks.join(" ")));
    if let Some(a) = &local.last_action {
        line(format!(
            "- 最近动作：{} → {}（{} ~ {}）",
            a.action, a.status, a.started_at, a.finished_at
        ));
    }

    line(String::new());
    line("## Tailscale".into());
    if ts.available {
        line(format!("- 版本 {}，后端状态 {}", ts.version, ts.backend_state));
        line(format!(
            "- 本机 {}，公网端点 {}，国内直连 {}，主 DERP {}",
            ts.self_node.ips.first().cloned().unwrap_or_default(),
            ts.self_node.public_endpoint.clone().unwrap_or_else(|| "-".into()),
            yes(ts.self_node.domestic_direct),
            ts.self_node.home_derp
        ));
        for p in &ts.peers {
            line(format!(
                "- {}（{}）：{}，路径 {}{}，收 {:.1} MB / 发 {:.1} MB",
                p.short_name,
                p.os,
                if p.online { "在线" } else { "离线" },
                p.path.label,
                if p.path.detail.is_empty() { String::new() } else { format!(" [{}]", p.path.detail) },
                p.rx_bytes as f64 / 1_048_576.0,
                p.tx_bytes as f64 / 1_048_576.0
            ));
        }
    } else {
        line(format!("- 不可用：{}", ts.error.clone().unwrap_or_default()));
    }

    line(String::new());
    match log {
    EngineLog::Apollo(apollo) => {
        line("## Apollo 会话".into());
        let s = &apollo.summary;
        line(format!(
            "- 版本 {}，应用 {}，客户端 {}，连接中 {}（{}）",
            opt(&s.apollo_version),
            opt(&s.app_name),
            opt(&s.client_name),
            yes(s.connected),
            s.session_state
        ));
        line(format!(
            "- 请求 {}@{}fps，采集帧率 {}，码率 客户端 {} kbps / 主机 {} kbps，编码器 {} {}",
            opt(&s.requested_resolution),
            opt(&s.requested_fps),
            opt(&s.capture_fps),
            opt(&s.client_bitrate_kbps),
            opt(&s.host_bitrate_kbps),
            opt(&s.encoder),
            opt(&s.encoder_detail)
        ));
        if let Some(note) = &s.bitrate_note {
            line(format!("- 码率提示：{note}"));
        }
        line(format!("- 本次会话错误 {} 条（日志尾部共 {} 条）", s.recent_errors, s.total_errors));
        for e in &s.recent_error_samples {
            line(format!("  · {e}"));
        }

    }
    EngineLog::Osmium(osmium) => {
        line("## Osmium 会话".into());
        let s = &osmium.summary;
        line(format!("- 日志来源 {}，信令已注册 {}，账号已认证 {}",
            osmium.source, yes(s.signaling_registered), yes(s.account_authenticated)));
        if let Some(error) = &osmium.error {
            line(format!("- {}", sanitize_osmium(error)));
        }
        if let Some(route) = &s.latest_route {
            line(format!("- 最近路径 {} · {} · {}", route.label, opt(&route.endpoint), route.timestamp));
        }
        if let Some(e) = &s.encoder {
            line(sanitize_osmium(&format!("- 编码器 {} {}，GPU {}，{} @ {} fps，目标码率 {} kbps",
                e.name, e.codec, e.gpu, e.resolution, e.target_fps, e.target_kbps)));
        }
        if let Some(t) = &s.latest_timing {
            line(format!("- 有效码率 {} kbps，编码 {:.1} fps，丢包 {:.1}%，编码 {:.2} ms，发送 {:.2} ms，拥塞等级 {}",
                t.eff_kbps, t.encoded_fps, t.loss_pct, t.encode_ms, t.send_ms, t.congestion_level));
        }
        for (label, rows) in [("警告", &osmium.warnings), ("错误", &osmium.errors)] {
            for entry in rows.iter().rev().take(5) {
                line(format!("  · {label} {}", sanitize_osmium(&entry.text)));
            }
        }
    }
    }

    line(String::new());
    line("## 云端中继".into());
    match aliyun {
        Some(a) if a.ok => {
            line(format!(
                "- tailscaled {}（开机 {}），UDP {} 监听 {}，RelayServerPort {}，静态端点 {}",
                a.svc_active,
                a.svc_enabled,
                a.relay_port,
                yes(a.udp_listening),
                opt(&a.relay_port_configured),
                if a.relay_endpoints.is_empty() { "-".into() } else { a.relay_endpoints.clone() }
            ));
            line(format!(
                "- 吞吐 入 {} / 出 {} Mbps，tailscaled CPU {}% / 内存 {} MB，Load {}，可用内存 {} MiB",
                opt(&a.rx_mbps),
                opt(&a.tx_mbps),
                opt(&a.ts_cpu_pct),
                opt(&a.ts_rss_mb),
                a.loadavg,
                opt(&a.mem_avail_mib)
            ));
            line(format!(
                "- UDP InErrors {} / RcvbufErrors {} / SndbufErrors {}，rmem_max {} / wmem_max {}（已优化 {}）",
                opt(&a.udp.in_errors),
                opt(&a.udp.rcvbuf_errors),
                opt(&a.udp.sndbuf_errors),
                opt(&a.rmem_max),
                opt(&a.wmem_max),
                yes(a.tuning_applied)
            ));
            line(format!(
                "- /healthz {} {} ms",
                a.health.status.map(|v| v.to_string()).unwrap_or_else(|| a.health.error.clone().unwrap_or_default()),
                a.health.ms
            ));
        }
        Some(a) => line(format!("- 最近一次采集失败：{}", a.error.clone().unwrap_or_default())),
        None => line("- 本次运行尚未采集（请在「云端中继」页刷新后再复制）".into()),
    }

    let keep = [aliyun_host, relay_endpoint.split(':').next().unwrap_or("")];
    let text = sanitize_text(&out);
    mask_public_ipv4(&mask_public_ipv6(&text, &keep), &keep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_services::{PortInfo, TaskInfo};

    #[test]
    fn sanitizes_sensitive_content() {
        // 私钥块与节点密钥都由片段拼接构造，仓库里不出现完整的密钥文本
        let pem = ["-----BEGIN OPENSSH ", "PRIVATE KEY-----", " DUMMYKEYPAYLOAD ", "-----END OPENSSH ", "PRIVATE KEY-----"].concat();
        let input = format!(
            "login user@example.com nodekey:DUMMYNODEPAYLOAD password=hunter2 token: abc123 path C:\\Users\\alice\\.ssh\\id {pem}"
        );
        let out = sanitize_text(&input);
        assert!(!out.contains("user@example.com"));
        assert!(!out.contains("DUMMYNODEPAYLOAD"));
        assert!(!out.contains("hunter2"));
        assert!(!out.contains("abc123"));
        assert!(!out.contains("alice"));
        assert!(!out.contains("DUMMYKEYPAYLOAD"));
        assert!(out.contains("nodekey:***"));
        assert!(out.contains("[已移除私钥块]"));
    }

    #[test]
    fn masks_public_ip_but_keeps_private_and_relay() {
        let s = "端点 8.8.8.8:13976 内网 192.168.1.50 tailnet 100.64.0.10 中继 203.0.113.20:40000";
        let out = mask_public_ipv4(s, &["203.0.113.20"]);
        assert!(out.contains("8.8.*.*:13976"));
        assert!(out.contains("192.168.1.50"));
        assert!(out.contains("100.64.0.10"));
        assert!(out.contains("203.0.113.20:40000"));
    }

    #[test]
    fn masks_public_ipv6_in_all_notations() {
        for (input, want) in [
            ("端点 [2001:db8:1234:5678:9abc:def0:1111:2222]:41641", "端点 [2001:db8:*:*]:41641"),
            ("地址2001:0DB8::1。", "地址2001:db8:*:*。"),
            ("IPv6:2001:db8::abcd", "IPv6:2001:db8:*:*"),
            ("addr=2001:db8:1::5, ok", "addr=2001:db8:*:*, ok"),
            ("2001:db8:1:2:3:4:5:6:41641", "2001:db8:*:*:41641"),
            ("前缀 2001:db8:1:2::/64", "前缀 2001:db8:*:*/64"),
            ("2001:db8::1: 连接失败", "2001:db8:*:*: 连接失败"),
            ("2001:db8::1%12", "2001:db8:*:*%12"),
            ("::ffff:0808:0808", "0:0:*:*"),
            ("64:ff9b::8.8.8.8", "64:ff9b:*:*"),
        ] {
            assert_eq!(mask_public_ipv6(input, &[]), want, "输入 {input:?}");
        }
    }

    #[test]
    fn ipv6_masking_keeps_private_relay_and_plain_text() {
        for text in [
            "fd7a:115c:a1e0::1",
            "fd7a:db8:a1e0::1",
            "fe80::2001:db8:1:1",
            "::1 ::",
            "::ffff:192.168.1.50",
            "2026-11-25 10:01:00.123",
            "std::env Decade::face",
            "aa:bb:cc:dd:ee:ff",
            "203.0.113.20:40000:vni:7",
        ] {
            assert_eq!(mask_public_ipv6(text, &[]), text);
        }
        assert_eq!(mask_public_ipv6("[2001:db8:4000::0:1]:40000", &["2001:db8:4000::1"]), "[2001:db8:4000::0:1]:40000");
    }

    #[test]
    fn sanitizes_common_credential_fields() {
        for input in [
            r#"{"password": "LEAK one LEAK"}"#,
            r#"{"password":"LEAK\"LEAK"}"#,
            r#"{\"token\":\"LEAK\"}"#,
            r#"password="LEAK"#,
            "{'client_secret': 'LEAK LEAK'}",
            "access_token=LEAK",
            "refresh-token: LEAK",
            "AccessKeyId=LEAK AccessKeySecret=LEAK",
            "x-api-key: LEAK",
            "PRIVATE_KEY=LEAK",
            "passphrase = LEAK",
            "session_id=LEAK",
            "Authorization: Basic LEAK==",
            "Authorization: Bearer LEAK.LEAK",
            "token: Bearer LEAK123",
            "Cookie: a=LEAK; b=LEAK",
            "Set-Cookie: sid=LEAK; Path=/",
            "密码：LEAK",
            "令牌=LEAK",
        ] {
            let out = sanitize_text(input);
            assert!(!out.contains("LEAK"), "{input:?} 泄露为 {out:?}");
            assert!(out.contains("***"), "{input:?} → {out:?}");
        }
        // 只移除敏感值，保留其余字段与普通文本
        assert_eq!(sanitize_text(r#"{"token":"abc","port":47990}"#), r#"{"token":***,"port":47990}"#);
        assert_eq!(sanitize_text("host key verification failed: 22"), "host key verification failed: 22");
    }

    #[test]
    fn masks_osmium_ids_and_public_candidates() {
        // 32 位十六进制会话号由片段拼出，仓库里不出现真实会话标识
        let session = "abcdef0123456789".repeat(2);
        let text = format!(
            "Registered on signaling server as 123456789; failed for 987654321 \
             session {session} STUN reflexive 203.0.113.20:444 \
             candidates=[2001:db8:1234:5678::abcd]:555,192.168.1.51:666,100.64.0.10:777"
        );
        let out = sanitize_osmium(&text);
        for id in ["123456789", "987654321", session.as_str(), "203.0.113.20", "5678::abcd"] {
            assert!(!out.contains(id), "{out}");
        }
        assert!(out.contains("as ***") && out.contains("for ***"));
        assert!(out.contains("192.168.1.51:666") && out.contains("100.64.0.10:777"));
    }

    #[test]
    fn summary_masks_ipv6_and_marks_failed_queries_unknown() {
        let local = LocalStatus {
            services: Vec::new(),
            ports: vec![PortInfo { port: 47984, listening: false, pid: None }],
            ports_checked: false,
            virtual_display: Default::default(),
            osmium_runtime: Default::default(),
            tasks: vec![TaskInfo { name: "RemoteStream-Start".into(), action: "start".into(), registered: None }],
            tasks_ready: false,
            last_action: None,
            checked_at_ms: 0,
            elapsed_ms: 0,
        };
        let mut ts = TailscaleStatus { available: true, ..Default::default() };
        ts.self_node.public_endpoint = Some("[2001:db8:1234::abcd]:41641".into());
        let apollo = crate::apollo_log::read_report(std::path::Path::new("Z:\\不存在\\sunshine.log"), 10);
        let out = build_summary("1.0.0", "203.0.113.20:40000", "203.0.113.20", &local, &ts, &EngineLog::Apollo(apollo), None);
        assert!(out.contains("[2001:db8:*:*]:41641") && !out.contains("abcd"), "{out}");
        assert!(out.contains("47984?"), "端口查询失败不能显示为未监听：{out}");
        assert!(out.contains("RemoteStream-Start?"), "{out}");
    }
}
