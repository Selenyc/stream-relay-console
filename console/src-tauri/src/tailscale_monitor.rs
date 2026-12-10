//! Tailscale 本机与 Tailnet 设备监控：`status --json` 解析、路径分类、`tailscale ping` 测延迟、
//! ICMP 快速 ping 与实时速率计算。

use crate::config_store::{is_valid_host, ConsoleConfig};
use crate::proc_util::{self, now_ms};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ 原始 JSON 结构

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RawStatus {
    #[serde(rename = "Version")]
    version: String,
    #[serde(rename = "BackendState")]
    backend_state: String,
    #[serde(rename = "TailscaleIPs")]
    tailscale_ips: Option<Vec<String>>,
    #[serde(rename = "Self")]
    self_node: Option<RawPeer>,
    #[serde(rename = "Peer")]
    peer: Option<HashMap<String, RawPeer>>,
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(default)]
pub struct RawPeer {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "HostName")]
    pub host_name: String,
    #[serde(rename = "DNSName")]
    pub dns_name: String,
    #[serde(rename = "OS")]
    pub os: String,
    #[serde(rename = "TailscaleIPs")]
    pub tailscale_ips: Option<Vec<String>>,
    #[serde(rename = "Addrs")]
    pub addrs: Option<Vec<String>>,
    #[serde(rename = "CurAddr")]
    pub cur_addr: String,
    #[serde(rename = "Relay")]
    pub relay: String,
    #[serde(rename = "PeerRelay")]
    pub peer_relay: String,
    #[serde(rename = "RxBytes")]
    pub rx_bytes: u64,
    #[serde(rename = "TxBytes")]
    pub tx_bytes: u64,
    #[serde(rename = "Online")]
    pub online: bool,
    #[serde(rename = "Active")]
    pub active: bool,
    #[serde(rename = "KeyExpiry")]
    pub key_expiry: Option<String>,
    #[serde(rename = "LastSeen")]
    pub last_seen: String,
    #[serde(rename = "LastHandshake")]
    pub last_handshake: String,
}

// ------------------------------------------------------------------ 输出结构

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// 内网 / 公网 P2P 直连
    Direct,
    /// 经 Peer Relay（命中配置的中继端点）
    PeerRelay,
    /// 经 Tailscale 官方 DERP（海外）中继
    Derp,
    /// 在线但当前无活动连接
    Idle,
    /// 离线
    Offline,
    /// 有路径信息但无法识别（绝不当作直连）
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathInfo {
    pub kind: PathKind,
    pub label: String,
    pub detail: String,
    /// 是否命中配置的阿里云中继端点
    pub hits_aliyun: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointInfo {
    pub addr: String,
    /// public / lan / cgnat / other
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SelfInfo {
    pub host_name: String,
    pub dns_name: String,
    pub ips: Vec<String>,
    pub endpoints: Vec<EndpointInfo>,
    pub public_endpoint: Option<String>,
    pub domestic_direct: bool,
    pub home_derp: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInfo {
    pub id: String,
    pub host_name: String,
    pub short_name: String,
    pub os: String,
    pub ips: Vec<String>,
    pub online: bool,
    pub active: bool,
    pub cur_addr: String,
    pub peer_relay: String,
    pub relay: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub key_expiry: Option<String>,
    pub last_seen: String,
    pub path: PathInfo,
    pub is_relay_node: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleStatus {
    pub available: bool,
    pub error: Option<String>,
    pub backend_state: String,
    pub version: String,
    pub self_node: SelfInfo,
    pub peers: Vec<PeerInfo>,
    pub total_rx_bytes: u64,
    pub total_tx_bytes: u64,
    pub checked_at_ms: u64,
}

// ------------------------------------------------------------------ 工具函数

pub fn derp_region_name(code: &str) -> &'static str {
    match code {
        "hkg" => "香港",
        "tok" => "东京",
        "sin" => "新加坡",
        "sfo" => "旧金山",
        "lax" => "洛杉矶",
        "sea" => "西雅图",
        "nyc" => "纽约",
        "fra" => "法兰克福",
        "lhr" => "伦敦",
        "syd" => "悉尼",
        "blr" => "班加罗尔",
        "dfw" => "达拉斯",
        "ord" => "芝加哥",
        "par" => "巴黎",
        "ams" => "阿姆斯特丹",
        "mia" => "迈阿密",
        "tor" => "多伦多",
        "sao" => "圣保罗",
        "jnb" => "约翰内斯堡",
        "waw" => "华沙",
        "mad" => "马德里",
        "hnl" => "檀香山",
        "nue" => "纽伦堡",
        "dbi" => "迪拜",
        "nai" => "内罗毕",
        "den" => "丹佛",
        _ => "海外",
    }
}

/// 从 `ip:port` / `[ipv6]:port` 中取出 IP。
pub fn split_host(addr: &str) -> Option<IpAddr> {
    let a = addr.trim();
    if let Some(rest) = a.strip_prefix('[') {
        let end = rest.find(']')?;
        // 链路本地地址可能带网卡标识，如 [fe80::1%12]:41641
        return rest[..end].split('%').next()?.parse().ok();
    }
    if let Ok(ip) = a.parse::<IpAddr>() {
        return Some(ip);
    }
    let (host, _) = a.rsplit_once(':')?;
    host.parse().ok()
}

/// 地址类别：lan（RFC1918/链路本地/ULA）、cgnat（100.64/10）、public、other。
pub fn addr_kind(ip: &IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_private() || v4.is_link_local() || v4.is_loopback() {
                "lan"
            } else if o[0] == 100 && (64..=127).contains(&o[1]) {
                "cgnat"
            } else if v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast() || v4.is_documentation() {
                "other"
            } else {
                "public"
            }
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            if v6.is_loopback() || (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80 {
                "lan"
            } else if v6.is_unspecified() || v6.is_multicast() {
                "other"
            } else {
                "public"
            }
        }
    }
}

/// 按底层端点地址判断直连类型；无法解析或非单播地址归为未知，不默认当作公网直连。
fn classify_endpoint(addr: &str) -> (PathKind, String) {
    match split_host(addr).map(|ip| addr_kind(&ip)) {
        Some("lan") => (PathKind::Direct, "内网直连".into()),
        Some("public" | "cgnat") => (PathKind::Direct, "公网直连".into()),
        _ => (PathKind::Unknown, "未知路径".into()),
    }
}

/// 设备路径分类。
pub fn classify_path(
    online: bool,
    cur_addr: &str,
    peer_relay: &str,
    relay: &str,
    active: bool,
    relay_endpoint: &str,
) -> PathInfo {
    if !online {
        return PathInfo { kind: PathKind::Offline, label: "离线".into(), detail: String::new(), hits_aliyun: false };
    }
    let peer_relay = peer_relay.trim();
    if !peer_relay.is_empty() {
        let hits = !relay_endpoint.is_empty() && peer_relay.contains(relay_endpoint);
        let label = if hits {
            format!("云端中继 {relay_endpoint}")
        } else {
            "Peer Relay 中继".to_string()
        };
        return PathInfo { kind: PathKind::PeerRelay, label, detail: peer_relay.to_string(), hits_aliyun: hits };
    }
    let cur = cur_addr.trim();
    if !cur.is_empty() {
        let (kind, label) = classify_endpoint(cur);
        return PathInfo { kind, label, detail: cur.to_string(), hits_aliyun: false };
    }
    let relay = relay.trim();
    if active && !relay.is_empty() {
        return PathInfo {
            kind: PathKind::Derp,
            label: format!("海外 DERP（{}）", derp_region_name(relay)),
            detail: relay.to_string(),
            hits_aliyun: false,
        };
    }
    PathInfo {
        kind: PathKind::Idle,
        label: "空闲（未建立连接）".into(),
        detail: if relay.is_empty() { String::new() } else { format!("主 DERP：{}", derp_region_name(relay)) },
        hits_aliyun: false,
    }
}

fn short_name(peer: &RawPeer) -> String {
    let first = peer.dns_name.split('.').next().unwrap_or("").trim();
    if first.is_empty() {
        peer.host_name.to_lowercase().replace(' ', "-")
    } else {
        first.to_string()
    }
}

/// 判断节点是否承担 Peer Relay 角色：只按配置中的 `relay_node_name` 匹配（短名或主机名，不区分大小写）；
/// 未配置时一律返回 false，避免把任意节点误标成中继。
pub fn is_relay_peer(short: &str, host_name: &str, relay_node_name: &str) -> bool {
    let wanted = relay_node_name.trim();
    if wanted.is_empty() {
        return false;
    }
    short.eq_ignore_ascii_case(wanted) || host_name.eq_ignore_ascii_case(wanted)
}

/// 解析 `tailscale status --json` 文本。
pub fn parse_status_json(text: &str, cfg: &ConsoleConfig) -> Result<TailscaleStatus, String> {
    let raw: RawStatus = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("tailscale status JSON 解析失败：{e}"))?;
    let relay_endpoint = cfg.relay_endpoint();

    let mut status = TailscaleStatus {
        available: true,
        backend_state: raw.backend_state.clone(),
        version: raw.version.split('-').next().unwrap_or("").to_string(),
        checked_at_ms: now_ms(),
        ..Default::default()
    };

    if let Some(me) = raw.self_node.as_ref() {
        let endpoints: Vec<EndpointInfo> = me
            .addrs
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|addr| {
                let kind = split_host(&addr).map(|ip| addr_kind(&ip)).unwrap_or("other").to_string();
                EndpointInfo { addr, kind }
            })
            .collect();
        // Tailscale 把 STUN 探测到的公网端点排在首位
        let public_endpoint = endpoints.iter().find(|e| e.kind == "public").map(|e| e.addr.clone());
        // 前缀只与地址部分比较：IPv6 端点形如 `[addr]:port`，需要先去掉方括号与端口
        let domestic_direct = public_endpoint
            .as_deref()
            .map(|ep| {
                let host = ep.trim_start_matches('[').split(']').next().unwrap_or(ep);
                cfg.domestic_endpoint_prefixes.iter().any(|p| host.starts_with(p.as_str()))
            })
            .unwrap_or(false);
        status.self_node = SelfInfo {
            host_name: me.host_name.clone(),
            dns_name: me.dns_name.trim_end_matches('.').to_string(),
            ips: me.tailscale_ips.clone().or_else(|| raw.tailscale_ips.clone()).unwrap_or_default(),
            endpoints,
            public_endpoint,
            domestic_direct,
            home_derp: me.relay.clone(),
        };
    }

    let mut peers: Vec<PeerInfo> = raw
        .peer
        .unwrap_or_default()
        .into_values()
        .map(|p| {
            let path = classify_path(p.online, &p.cur_addr, &p.peer_relay, &p.relay, p.active, &relay_endpoint);
            let short = short_name(&p);
            let is_relay_node = is_relay_peer(&short, &p.host_name, &cfg.relay_node_name);
            PeerInfo {
                id: p.id.clone(),
                host_name: p.host_name.clone(),
                short_name: short,
                os: p.os.clone(),
                ips: p.tailscale_ips.clone().unwrap_or_default(),
                online: p.online,
                active: p.active,
                cur_addr: p.cur_addr.clone(),
                peer_relay: p.peer_relay.clone(),
                relay: p.relay.clone(),
                rx_bytes: p.rx_bytes,
                tx_bytes: p.tx_bytes,
                key_expiry: p.key_expiry.clone().filter(|k| !k.is_empty() && !k.starts_with("0001-")),
                last_seen: p.last_seen.clone(),
                path,
                is_relay_node,
            }
        })
        .collect();
    peers.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.short_name.cmp(&b.short_name)));
    status.total_rx_bytes = peers.iter().map(|p| p.rx_bytes).sum();
    status.total_tx_bytes = peers.iter().map(|p| p.tx_bytes).sum();
    status.peers = peers;
    Ok(status)
}

/// 调用 `tailscale.exe status --json`。
pub fn query_status(cfg: &ConsoleConfig) -> TailscaleStatus {
    let out = proc_util::run(&cfg.tailscale_cli, &["status", "--json"], Duration::from_secs(8));
    match out {
        Ok(o) if o.truncated => TailscaleStatus {
            available: false,
            error: Some("tailscale status 输出超过大小上限，已截断".into()),
            backend_state: "Unavailable".into(),
            checked_at_ms: now_ms(),
            ..Default::default()
        },
        Ok(o) if !o.stdout.trim().is_empty() && o.stdout.trim_start().starts_with('{') => {
            parse_status_json(&o.stdout, cfg).unwrap_or_else(|e| TailscaleStatus {
                available: false,
                error: Some(e),
                checked_at_ms: now_ms(),
                ..Default::default()
            })
        }
        Ok(o) => TailscaleStatus {
            available: false,
            error: Some(if o.timed_out {
                "tailscale status 超时".into()
            } else {
                let t = o.combined();
                if t.trim().is_empty() { "Tailscale 服务未运行".into() } else { t.trim().chars().take(240).collect() }
            }),
            backend_state: "Stopped".into(),
            checked_at_ms: now_ms(),
            ..Default::default()
        },
        Err(e) => TailscaleStatus {
            available: false,
            error: Some(e),
            backend_state: "Unavailable".into(),
            checked_at_ms: now_ms(),
            ..Default::default()
        },
    }
}

// ------------------------------------------------------------------ tailscale ping

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PingHop {
    pub via: String,
    pub kind: PathKind,
    pub label: String,
    pub ms: f64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PingReport {
    pub target: String,
    pub ok: bool,
    pub hops: Vec<PingHop>,
    pub timeouts: u32,
    pub min_ms: Option<f64>,
    pub avg_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub final_label: String,
    pub hint: Option<String>,
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

static PONG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^pong from (\S+) \(([^)]*)\) via (.+?) in ((?:[0-9]+(?:\.[0-9]+)?\s*(?:ns|us|µs|μs|ms|h|m|s))+)(?:[^0-9A-Za-z]|$)")
        .expect("pong regex")
});
static DURATION_PART_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]+(?:\.[0-9]+)?)\s*(ns|us|µs|μs|ms|h|m|s)").expect("duration regex")
});

/// 解析 Go `time.Duration` 文本并换算为毫秒：`1.2s`、`120ms`、`500µs`、`1m2.5s`。
/// 微秒同时接受 U+00B5（µ）与 U+03BC（μ）；含无法识别的内容时返回 None。
pub fn parse_go_duration_ms(text: &str) -> Option<f64> {
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    let mut total = 0.0;
    while !rest.is_empty() {
        let c = DURATION_PART_RE.captures(rest)?;
        let value: f64 = c[1].parse().ok()?;
        total += match &c[2] {
            "ns" => value / 1_000_000.0,
            "us" | "µs" | "μs" => value / 1000.0,
            "ms" => value,
            "s" => value * 1000.0,
            "m" => value * 60_000.0,
            _ => value * 3_600_000.0,
        };
        rest = &rest[c[0].len()..];
    }
    Some(total)
}

/// 把 `via` 片段分类为路径。
pub fn classify_via(via: &str, relay_endpoint: &str) -> (PathKind, String) {
    let v = via.trim();
    if let Some(rest) = v.strip_prefix("DERP(") {
        let code = rest.trim_end_matches(')');
        return (PathKind::Derp, format!("海外 DERP（{}）", derp_region_name(code)));
    }
    if v.starts_with("peer-relay") {
        if !relay_endpoint.is_empty() && v.contains(relay_endpoint) {
            return (PathKind::PeerRelay, format!("云端中继 {relay_endpoint}"));
        }
        return (PathKind::PeerRelay, "Peer Relay 中继".into());
    }
    classify_endpoint(v)
}

/// 解析 `tailscale ping` 输出。
pub fn parse_ping_output(target: &str, output: &str, relay_endpoint: &str) -> PingReport {
    let mut report = PingReport { target: target.to_string(), ..Default::default() };
    let mut unparsed_pong = false;
    for line in output.lines() {
        let line = line.trim();
        let pong = PONG_RE.captures(line).and_then(|c| Some((c[3].to_string(), parse_go_duration_ms(&c[4])?)));
        if let Some((via, ms)) = pong {
            let (kind, label) = classify_via(&via, relay_endpoint);
            report.hops.push(PingHop { via, kind, label, ms });
        } else if line.starts_with("pong from ") {
            unparsed_pong = true;
        } else if line.contains("timed out") || line.starts_with("timeout") {
            report.timeouts += 1;
        } else if line.contains("no matching peer") || line.contains("unknown peer") {
            report.error = Some("找不到该设备（no matching peer）".into());
        } else if line.contains("is local Tailscale IP") {
            report.error = Some("目标是本机 IP".into());
        }
    }
    if report.hops.is_empty() && unparsed_pong {
        report.error.get_or_insert_with(|| "已收到回应，但无法识别延迟格式".into());
    }
    if !report.hops.is_empty() {
        let vals: Vec<f64> = report.hops.iter().map(|h| h.ms).collect();
        let min = vals.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let avg = vals.iter().sum::<f64>() / vals.len() as f64;
        report.min_ms = Some(min);
        report.max_ms = Some(max);
        report.avg_ms = Some((avg * 10.0).round() / 10.0);
        report.ok = true;
        report.final_label = report.hops.last().map(|h| h.label.clone()).unwrap_or_default();
        if report.hops.iter().all(|h| h.kind == PathKind::Derp) {
            report.hint = Some("全程经海外 DERP 中继：若对端在外网，可尝试「重启 Tailscale」以促使重新协商云端中继。".into());
        }
    } else if report.error.is_none() {
        report.final_label = "无响应".into();
        if report.timeouts >= 2 {
            report.hint = Some(
                "连续超时：对端可能离线，或手机切换网络后本机仍缓存了过期的 disco key / 端点。建议点击「重启 Tailscale」后重试。"
                    .into(),
            );
        }
    }
    report
}

/// 校验 ping 目标：只允许 IP 或合法主机名，禁止以 `-` 开头。
pub fn is_valid_ping_target(target: &str) -> bool {
    is_valid_host(target)
}

/// 执行 `tailscale ping --c 5 --timeout 4s --until-direct=false <target>`。
pub fn tailscale_ping(cfg: &ConsoleConfig, target: &str) -> PingReport {
    let start = Instant::now();
    if !is_valid_ping_target(target) {
        return PingReport { target: target.into(), error: Some("目标地址非法".into()), ..Default::default() };
    }
    let args = ["ping", "--c", "5", "--timeout", "4s", "--until-direct=false", target];
    let mut report = match proc_util::run(&cfg.tailscale_cli, &args, Duration::from_secs(26)) {
        Ok(out) => {
            let mut r = parse_ping_output(target, &out.combined(), &cfg.relay_endpoint());
            if out.timed_out && r.hops.is_empty() {
                r.error.get_or_insert_with(|| "tailscale ping 超时".into());
            }
            r
        }
        Err(e) => PingReport { target: target.into(), error: Some(e), ..Default::default() },
    };
    report.elapsed_ms = start.elapsed().as_millis() as u64;
    report
}

// ------------------------------------------------------------------ ICMP 快速 ping

static ICMP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:时间|time)\s*([=<])\s*([0-9]+(?:\.[0-9]+)?)\s*ms").expect("icmp regex")
});

/// 解析 Windows `ping -n 1` 输出中的往返时间（兼容中文/英文；`<1ms` 记为 0.5）。
pub fn parse_icmp_ms(output: &str) -> Option<f64> {
    let c = ICMP_RE.captures(output)?;
    let v: f64 = c.get(2)?.as_str().parse().ok()?;
    if c.get(1)?.as_str() == "<" {
        Some((v / 2.0).max(0.5))
    } else {
        Some(v)
    }
}

/// `ping -n 1 -w 1200 <ip>`；仅接受 IP 地址。
pub fn icmp_ping(ip: &str) -> Result<Option<f64>, String> {
    let addr: IpAddr = ip.trim().parse().map_err(|_| "仅支持 IP 地址".to_string())?;
    let s = addr.to_string();
    let out = proc_util::run("ping.exe", &["-n", "1", "-w", "1200", &s], Duration::from_secs(4))?;
    Ok(parse_icmp_ms(&out.stdout))
}

// ------------------------------------------------------------------ 实时速率

/// 由两次累计字节计数计算 Mbps；计数回退（服务重启）时返回 0。
pub fn rate_mbps(prev_bytes: u64, cur_bytes: u64, dt_secs: f64) -> f64 {
    if dt_secs <= 0.05 || cur_bytes < prev_bytes {
        return 0.0;
    }
    let mbps = (cur_bytes - prev_bytes) as f64 * 8.0 / dt_secs / 1_000_000.0;
    (mbps * 100.0).round() / 100.0
}

#[derive(Debug, Default)]
pub struct RateTracker {
    last: Option<(Instant, u64, u64)>,
}

impl RateTracker {
    /// 输入当前累计 tx/rx，返回 (tx_mbps, rx_mbps)；首个样本返回 None。
    pub fn update(&mut self, now: Instant, tx: u64, rx: u64) -> Option<(f64, f64)> {
        let result = self.last.map(|(t, ptx, prx)| {
            let dt = now.duration_since(t).as_secs_f64();
            (rate_mbps(ptx, tx, dt), rate_mbps(prx, rx, dt))
        });
        self.last = Some((now, tx, rx));
        result
    }
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeSample {
    pub ts_ms: u64,
    pub tailscale_running: bool,
    pub tx_mbps: Option<f64>,
    pub rx_mbps: Option<f64>,
    pub latency_ms: Option<f64>,
    pub active_peers: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ConsoleConfig {
        ConsoleConfig {
            aliyun_host: "203.0.113.20".into(),
            relay_node_name: "relay-node".into(),
            domestic_endpoint_prefixes: vec!["2001:db8:".into()],
            ..ConsoleConfig::default()
        }
    }

    const STATUS_JSON: &str = r#"{
      "Version": "1.104.7-tfb3b9b296-g0651cc45e",
      "BackendState": "Running",
      "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"],
      "Self": {
        "ID": "self", "HostName": "workstation", "DNSName": "workstation.tailnet-example.ts.net.", "OS": "windows",
        "TailscaleIPs": ["100.64.0.1"],
        "Addrs": ["[2001:db8:1::1]:13976", "198.51.100.30:41641", "192.168.1.50:41641"],
        "CurAddr": "", "Relay": "hkg", "PeerRelay": "", "RxBytes": 0, "TxBytes": 0, "Online": true
      },
      "Peer": {
        "nodekey:a": {
          "ID": "n1", "HostName": "mobile-phone", "DNSName": "mobile-phone.tailnet-example.ts.net.", "OS": "android",
          "TailscaleIPs": ["100.64.0.10"], "Addrs": null, "CurAddr": "",
          "Relay": "hkg", "PeerRelay": "203.0.113.20:40000:vni:7", "RxBytes": 1000, "TxBytes": 250000000,
          "Online": true, "Active": true, "KeyExpiry": "2030-01-01T00:00:00Z"
        },
        "nodekey:b": {
          "ID": "n2", "HostName": "relay-node", "DNSName": "relay-node.tailnet-example.ts.net.", "OS": "linux",
          "TailscaleIPs": ["100.64.0.12"], "CurAddr": "", "Relay": "sfo", "PeerRelay": "",
          "RxBytes": 0, "TxBytes": 0, "Online": true, "Active": false
        },
        "nodekey:c": {
          "ID": "n3", "HostName": "tablet-client", "DNSName": "tablet-client.tailnet-example.ts.net.",
          "TailscaleIPs": ["100.64.0.11"], "CurAddr": "", "Relay": "sfo", "Online": false
        }
      },
      "User": {"1": {"LoginName": "someone@example.com"}}
    }"#;

    #[test]
    fn parses_status_and_classifies() {
        let st = parse_status_json(STATUS_JSON, &cfg()).expect("parse");
        assert_eq!(st.version, "1.104.7");
        assert_eq!(st.backend_state, "Running");
        assert_eq!(st.self_node.public_endpoint.as_deref(), Some("[2001:db8:1::1]:13976"));
        assert!(st.self_node.domestic_direct);
        assert_eq!(st.peers.len(), 3);
        // 在线排前，离线排后
        assert!(!st.peers[2].online);
        let phone = st.peers.iter().find(|p| p.short_name == "mobile-phone").unwrap();
        assert_eq!(phone.path.kind, PathKind::PeerRelay);
        assert!(phone.path.hits_aliyun);
        assert!(phone.path.label.contains("203.0.113.20:40000"));
        let relay = st.peers.iter().find(|p| p.short_name == "relay-node").unwrap();
        assert!(relay.is_relay_node);
        assert_eq!(relay.path.kind, PathKind::Idle);
        let tablet = st.peers.iter().find(|p| p.short_name == "tablet-client").unwrap();
        assert_eq!(tablet.path.kind, PathKind::Offline);
        assert_eq!(st.total_tx_bytes, 250_000_000);
    }

    #[test]
    fn relay_node_flag_follows_config_only() {
        // 未配置 relayNodeName 时不标记任何节点
        let plain = ConsoleConfig { relay_node_name: String::new(), ..cfg() };
        let st = parse_status_json(STATUS_JSON, &plain).expect("parse");
        assert!(st.peers.iter().all(|p| !p.is_relay_node));
        // 主机名大小写不敏感
        let upper = ConsoleConfig { relay_node_name: "RELAY-NODE".into(), ..cfg() };
        let st = parse_status_json(STATUS_JSON, &upper).expect("parse");
        assert_eq!(st.peers.iter().filter(|p| p.is_relay_node).count(), 1);
        assert!(!is_relay_peer("relay-node", "relay-node", "  "));
        assert!(is_relay_peer("relay-node", "Relay Node", "relay node"));
    }

    #[test]
    fn path_classification_matrix() {
        let ep = "203.0.113.20:40000";
        assert_eq!(classify_path(false, "1.2.3.4:5", "", "hkg", true, ep).kind, PathKind::Offline);
        let d = classify_path(true, "192.168.1.50:41641", "", "hkg", true, ep);
        assert_eq!(d.kind, PathKind::Direct);
        assert_eq!(d.label, "内网直连");
        let p = classify_path(true, "[2001:db8:2::1]:5555", "", "hkg", true, ep);
        assert_eq!(p.kind, PathKind::Direct);
        assert_eq!(p.label, "公网直连");
        let r = classify_path(true, "", "203.0.113.20:40000:vni:3", "hkg", true, ep);
        assert_eq!(r.kind, PathKind::PeerRelay);
        assert!(r.hits_aliyun);
        let other = classify_path(true, "", "8.8.8.8:40000:vni:1", "hkg", true, ep);
        assert_eq!(other.kind, PathKind::PeerRelay);
        assert!(!other.hits_aliyun);
        let derp = classify_path(true, "", "", "tok", true, ep);
        assert_eq!(derp.kind, PathKind::Derp);
        assert!(derp.label.contains("东京"));
        assert_eq!(classify_path(true, "", "", "hkg", false, ep).kind, PathKind::Idle);
    }

    #[test]
    fn parses_ping_variants() {
        let ep = "203.0.113.20:40000";
        let out = "pong from mobile-phone (100.64.0.10) via DERP(hkg) in 155ms\n\
                   pong from mobile-phone (100.64.0.10) via peer-relay(203.0.113.20:40000:vni:12) in 48ms\n\
                   pong from mobile-phone (100.64.0.10) via peer-relay(203.0.113.20:40000:vni:12) in 45ms\n\
                   pong from mobile-phone (100.64.0.10) via 192.168.1.50:41641 in 5ms\n";
        let r = parse_ping_output("mobile-phone", out, ep);
        assert!(r.ok);
        assert_eq!(r.hops.len(), 4);
        assert_eq!(r.hops[0].kind, PathKind::Derp);
        assert_eq!(r.hops[1].kind, PathKind::PeerRelay);
        assert_eq!(r.hops[3].kind, PathKind::Direct);
        assert_eq!(r.hops[3].label, "内网直连");
        assert_eq!(r.min_ms, Some(5.0));
        assert_eq!(r.max_ms, Some(155.0));
        assert_eq!(r.avg_ms, Some(63.3));
        assert_eq!(r.final_label, "内网直连");
        assert!(r.hint.is_none());
    }

    #[test]
    fn parses_go_durations() {
        let cases = [
            ("1.2s", 1200.0),
            ("120ms", 120.0),
            ("500\u{b5}s", 0.5),
            ("500\u{3bc}s", 0.5),
            ("500us", 0.5),
            ("250000ns", 0.25),
            ("1m2.5s", 62_500.0),
            ("1h0m1s", 3_601_000.0),
            ("0s", 0.0),
            ("5 ms", 5.0),
        ];
        for (text, want) in cases {
            let got = parse_go_duration_ms(text).unwrap_or_else(|| panic!("{text} 应可解析"));
            assert!((got - want).abs() < 1e-9, "{text}: {got} != {want}");
        }
        for bad in ["", "12", "ms", "-5ms", "1.2.3s", "5msx", "1s 超时"] {
            assert_eq!(parse_go_duration_ms(bad), None, "{bad:?} 不应被接受");
        }
    }

    #[test]
    fn ping_output_supports_second_and_microsecond_latency() {
        let out = "pong from pad (100.64.0.11) via DERP(sfo) in 1.2s\n\
                   pong from pad (100.64.0.11) via 192.168.1.50:41641 in 500µs\n\
                   pong from pad (100.64.0.11) via 192.168.1.50:41641 in 120ms\n";
        let r = parse_ping_output("pad", out, "203.0.113.20:40000");
        assert!(r.ok);
        assert_eq!(r.hops.iter().map(|h| h.ms).collect::<Vec<_>>(), [1200.0, 0.5, 120.0]);
        assert_eq!((r.min_ms, r.max_ms), (Some(0.5), Some(1200.0)));

        // 无法识别的延迟既不能记成 0 ms，也不能说成“无响应”
        let bad = parse_ping_output("pad", "pong from pad (100.64.0.11) via DERP(sfo) in soon\n", "");
        assert!(!bad.ok && bad.hops.is_empty() && bad.min_ms.is_none());
        assert!(bad.error.is_some());
    }

    #[test]
    fn unknown_path_is_not_public_direct() {
        for via in ["", "some-new-transport", "0.0.0.0:41641", "[ff02::1]:41641"] {
            let (kind, label) = classify_via(via, "203.0.113.20:40000");
            assert_eq!(kind, PathKind::Unknown, "{via:?}");
            assert_eq!(label, "未知路径");
        }
        let p = classify_path(true, "some-new-transport", "", "hkg", true, "");
        assert_eq!((p.kind, p.label.as_str()), (PathKind::Unknown, "未知路径"));
        // 可识别的端点不受影响
        assert_eq!(classify_via("[2001:db8:2::1]:5555", ""), (PathKind::Direct, "公网直连".into()));
        assert_eq!(classify_via("[2001:db8:3::1]:41641", ""), (PathKind::Direct, "公网直连".into()));
        assert_eq!(classify_via("[fe80::1%12]:41641", ""), (PathKind::Direct, "内网直连".into()));
        assert_eq!(serde_json::to_string(&PathKind::Unknown).unwrap(), "\"unknown\"");
    }

    #[test]
    fn ping_timeouts_give_disco_hint() {
        let out = "ping \"100.64.0.11\" timed out\nping \"100.64.0.11\" timed out\nping \"100.64.0.11\" timed out\nno reply\n";
        let r = parse_ping_output("100.64.0.11", out, "203.0.113.20:40000");
        assert!(!r.ok);
        assert_eq!(r.timeouts, 3);
        assert!(r.hint.as_deref().unwrap().contains("disco key"));
    }

    #[test]
    fn ping_all_derp_hint() {
        let out = "pong from relay-node (100.64.0.12) via DERP(sfo) in 628ms\npong from relay-node (100.64.0.12) via DERP(sfo) in 369ms\n";
        let r = parse_ping_output("relay-node", out, "203.0.113.20:40000");
        assert!(r.ok);
        assert!(r.final_label.contains("旧金山"));
        assert!(r.hint.is_some());
    }

    #[test]
    fn ping_target_validation() {
        assert!(is_valid_ping_target("100.64.0.10"));
        assert!(is_valid_ping_target("mobile-phone"));
        assert!(!is_valid_ping_target("--c=1000"));
        assert!(!is_valid_ping_target("a;b"));
    }

    #[test]
    fn parses_icmp_output() {
        let zh = "正在 Ping 203.0.113.20 具有 32 字节的数据:\n来自 203.0.113.20 的回复: 字节=32 时间=33ms TTL=50\n";
        assert_eq!(parse_icmp_ms(zh), Some(33.0));
        let en = "Reply from 192.168.1.1: bytes=32 time<1ms TTL=64";
        assert_eq!(parse_icmp_ms(en), Some(0.5));
        assert_eq!(parse_icmp_ms("请求超时。"), None);
    }

    #[test]
    fn rate_calculation() {
        assert_eq!(rate_mbps(0, 2_500_000, 2.0), 10.0);
        assert_eq!(rate_mbps(5_000_000, 1_000, 2.0), 0.0, "计数回退视为 0");
        assert_eq!(rate_mbps(0, 1_000, 0.0), 0.0);
        let mut t = RateTracker::default();
        let t0 = Instant::now();
        assert!(t.update(t0, 0, 0).is_none());
        let (tx, rx) = t.update(t0 + Duration::from_secs(2), 5_000_000, 250_000).unwrap();
        assert_eq!(tx, 20.0);
        assert_eq!(rx, 1.0);
    }

    #[test]
    fn endpoint_kinds() {
        assert_eq!(addr_kind(&"192.168.1.50".parse().unwrap()), "lan");
        assert_eq!(addr_kind(&"100.64.0.10".parse().unwrap()), "cgnat");
        assert_eq!(addr_kind(&"2001:db8:1::1".parse().unwrap()), "public");
        assert_eq!(addr_kind(&"203.0.113.20".parse().unwrap()), "other", "文档示例地址不算公网");
        assert_eq!(split_host("[fd7a::1]:41641").map(|ip| addr_kind(&ip)), Some("lan"));
        assert_eq!(split_host("203.0.113.20:13976"), Some("203.0.113.20".parse().unwrap()));
    }
}
