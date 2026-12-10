//! 按当前引擎检查本机串流条件，再检查 Tailscale 与目标设备。
//!
//! 采集复用 `local_services` / `tailscale_monitor`；判定逻辑全部为纯函数（`build_report`），便于单测。

use crate::config_store::ConsoleConfig;
use crate::local_services::{self, DeviceInfo, OsmiumRuntimeInfo, PortInfo, ServiceInfo, SERVICE_APOLLO, SERVICE_OSMIUM, SERVICE_TAILSCALE};
use crate::osmium_log;
use crate::proc_util::now_ms;
use crate::tailscale_monitor::{self, PathKind, PeerInfo, PingReport, TailscaleStatus};
use serde::Serialize;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Skip,
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightItem {
    pub id: String,
    pub title: String,
    pub status: CheckStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightTarget {
    pub name: String,
    pub ip: String,
    pub online: bool,
    pub auto_selected: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightReport {
    /// 总状态：取所有检查项中最严重的一项（skip 不参与）
    pub overall: CheckStatus,
    /// 一句话结论
    pub headline: String,
    /// 当前引擎的本机检查与 Tailscale 登录是否全部就绪
    pub local_ready: bool,
    pub items: Vec<PreflightItem>,
    /// 首个失败（无失败时为首个告警）检查项 id
    pub first_issue: Option<String>,
    /// 针对首个问题的修复建议
    pub suggestion: Option<String>,
    pub target: Option<PreflightTarget>,
    pub ping: Option<PingReport>,
    pub checked_at_ms: u64,
    pub elapsed_ms: u64,
}

/// 采集到的原始输入（便于单测构造）。
#[derive(Debug, Clone)]
pub struct PreflightInputs {
    pub services: Vec<ServiceInfo>,
    pub engine: EngineChecks,
    pub tailscale: TailscaleStatus,
}

#[derive(Debug, Clone)]
pub enum EngineChecks {
    Apollo { ports: Vec<PortInfo>, ports_checked: bool, display: DeviceInfo },
    Osmium { runtime: OsmiumRuntimeInfo, signaling_registered: bool },
}

/// 目标设备选择结果。
#[derive(Debug, Clone, PartialEq)]
pub enum TargetSelection {
    /// Tailscale 未就绪，无法判定
    Unavailable,
    /// 指定的设备不存在
    NotFound(String),
    /// 未指定且没有在线客户端
    NoOnlineClient,
    /// 找到设备（可能离线）
    Found { name: String, ip: String, online: bool, auto: bool, path_label: String },
}

pub const ID_SERVICES: &str = "services";
pub const ID_PORTS: &str = "ports";
pub const ID_TAILSCALE: &str = "tailscale";
pub const ID_TARGET: &str = "target";
pub const ID_PING: &str = "ping";

const PENDING_E2E: &str = "本机就绪，外网端到端待验证";

fn peer_ip(p: &PeerInfo) -> String {
    p.ips
        .iter()
        .find(|i| i.contains('.'))
        .or_else(|| p.ips.first())
        .cloned()
        .unwrap_or_else(|| p.short_name.clone())
}

fn peer_matches(p: &PeerInfo, wanted: &str) -> bool {
    let w = wanted.trim().to_ascii_lowercase();
    p.short_name.to_ascii_lowercase() == w
        || p.host_name.to_ascii_lowercase() == w
        || p.ips.iter().any(|ip| ip.eq_ignore_ascii_case(&w))
}

pub fn tailscale_running(ts: &TailscaleStatus) -> bool {
    ts.available && ts.backend_state == "Running"
}

/// 选择目标设备：指定时按短名 / 主机名 / IP 匹配；未指定时选第一个在线的非中继客户端。
pub fn select_target(ts: &TailscaleStatus, requested: Option<&str>) -> TargetSelection {
    if !tailscale_running(ts) {
        return TargetSelection::Unavailable;
    }
    let found = |p: &PeerInfo, auto: bool| TargetSelection::Found {
        name: p.short_name.clone(),
        ip: peer_ip(p),
        online: p.online,
        auto,
        path_label: p.path.label.clone(),
    };
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(wanted) => match ts.peers.iter().find(|p| peer_matches(p, wanted)) {
            Some(p) => found(p, false),
            None => TargetSelection::NotFound(wanted.to_string()),
        },
        None => match ts.peers.iter().find(|p| p.online && !p.is_relay_node) {
            Some(p) => found(p, true),
            None => TargetSelection::NoOnlineClient,
        },
    }
}

/// 需要实测 ping 的目标地址（仅目标在线时）。
pub fn ping_target_of(sel: &TargetSelection) -> Option<String> {
    match sel {
        TargetSelection::Found { ip, online: true, .. } => Some(ip.clone()),
        _ => None,
    }
}

fn item(id: &str, title: &str, status: CheckStatus, detail: impl Into<String>) -> PreflightItem {
    PreflightItem { id: id.into(), title: title.into(), status, detail: detail.into() }
}

fn service_state<'a>(services: &'a [ServiceInfo], name: &str) -> &'a str {
    services.iter().find(|s| s.name == name).map(|s| s.state.as_str()).unwrap_or("unknown")
}

fn state_zh(state: &str) -> &str {
    match state {
        "running" => "运行中",
        "stopped" => "已停止",
        "start_pending" => "启动中",
        "stop_pending" => "停止中",
        "paused" => "已暂停",
        "not_found" => "未安装",
        _ => "状态未知",
    }
}

fn check_services(services: &[ServiceInfo], engine: &EngineChecks) -> (PreflightItem, Option<String>) {
    let osmium = matches!(engine, EngineChecks::Osmium { .. });
    let (name, label) = if osmium { (SERVICE_OSMIUM, "Osmium") } else { (SERVICE_APOLLO, "Apollo") };
    let a = service_state(services, name);
    let t = service_state(services, SERVICE_TAILSCALE);
    let mut detail = format!("{name} {} · Tailscale {}", state_zh(a), state_zh(t));
    let title = "本机双服务";
    if osmium {
        let start_type = |name: &str| services.iter().find(|s| s.name == name)
            .map_or("unknown", |s| s.start_type.as_str());
        let (a_type, t_type) = (start_type(name), start_type(SERVICE_TAILSCALE));
        detail.push_str(&format!(" · 启动类型 {a_type} / {t_type}"));
        if a != "not_found" && t != "not_found" && (a_type != "manual" || t_type != "manual") {
            return (item(ID_SERVICES, title, CheckStatus::Fail, detail),
                Some("请确认 OsmiumSvc 与 Tailscale 的启动类型均为 Manual。".into()));
        }
    }
    let other = if osmium { SERVICE_APOLLO } else { SERVICE_OSMIUM };
    let other_state = service_state(services, other);
    if a == "running" && !local_services::service_inactive(other_state) {
        detail.push_str(&format!(" · {other} {}", state_zh(other_state)));
        let status = if other_state == "running" { CheckStatus::Fail } else { CheckStatus::Warn };
        return (item(ID_SERVICES, title, status, detail),
            Some(format!("请确认另一引擎 {other} 已停止，再重新自检。")));
    }
    if a == "running" && t == "running" {
        return (item(ID_SERVICES, title, CheckStatus::Ok, detail), None);
    }
    let pending = |s: &str| s.ends_with("pending");
    if (a == "running" || pending(a)) && (t == "running" || pending(t)) {
        return (
            item(ID_SERVICES, title, CheckStatus::Warn, detail),
            Some("服务正在启动 / 停止中，请等待数秒后重新自检。".into()),
        );
    }
    let hint = if a == "not_found" || t == "not_found" {
        format!("检测到服务未安装，请确认 {label} 与 Tailscale 均已安装。")
    } else {
        format!("点击总览页的一键启动远程按钮，拉起 {name} 与 Tailscale 后重新自检。")
    };
    (item(ID_SERVICES, title, CheckStatus::Fail, detail), Some(hint))
}

fn check_ports(ports: &[PortInfo], checked: bool) -> (PreflightItem, Option<String>) {
    let title = "Apollo 串流端口";
    if !checked {
        return (
            item(ID_PORTS, title, CheckStatus::Warn, "netstat 端口查询失败，无法确认监听状态"),
            Some("端口查询失败（可能超时），稍后重新自检。".into()),
        );
    }
    let missing: Vec<String> = ports.iter().filter(|p| !p.listening).map(|p| p.port.to_string()).collect();
    if ports.is_empty() || !missing.is_empty() {
        let listening = ports.len() - missing.len();
        return (
            item(
                ID_PORTS,
                title,
                CheckStatus::Fail,
                format!("监听 {listening}/{} · 未监听：{}", ports.len(), missing.join(", ")),
            ),
            Some("Apollo 串流端口未就绪：确认 ApolloService 已运行；若已运行，点「Apollo 管理页」检查配置或查看日志页错误。".into()),
        );
    }
    let list: Vec<String> = ports.iter().map(|p| p.port.to_string()).collect();
    (item(ID_PORTS, title, CheckStatus::Ok, format!("全部监听：{}", list.join(", "))), None)
}

fn check_display(display: &DeviceInfo) -> (PreflightItem, Option<String>) {
    let status = if display.ok { CheckStatus::Ok } else { CheckStatus::Fail };
    let detail = if !display.found { "未找到 SudoVDA".into() }
        else if display.ok { "驱动正常".into() } else { display.status.clone() };
    let suggestion = (!display.ok).then(|| "确认 Apollo 的 SudoVDA 虚拟显示器驱动已安装并启用。".into());
    (item("virtual_display", "Apollo 虚拟屏", status, detail), suggestion)
}

fn check_osmium_profile(runtime: &OsmiumRuntimeInfo) -> (PreflightItem, Option<String>) {
    let auto = match runtime.service_auto_start {
        Some(true) => "1", Some(false) => "未开启", None => "未读取到 DWORD 值",
    };
    let ready = runtime.service_auto_start == Some(true) && runtime.service_profile_ready;
    let detail = format!("ServiceAutoStart {auto} · ServiceProfile 凭据{}", if runtime.service_profile_ready { "齐全" } else { "缺失" });
    let suggestion = (!ready).then(|| "在 Osmium 桌面端登录并开启服务模式自动启动，再检查 ServiceProfile。".into());
    (item("osmium_profile", "Osmium 无界面服务配置", if ready { CheckStatus::Ok } else { CheckStatus::Fail }, detail), suggestion)
}

fn check_tailscale(ts: &TailscaleStatus) -> (PreflightItem, Option<String>) {
    let title = "Tailscale 登录";
    if tailscale_running(ts) {
        let ip = ts.self_node.ips.iter().find(|i| i.contains('.')).cloned().unwrap_or_else(|| "-".into());
        let host = if ts.self_node.host_name.is_empty() { "本机".to_string() } else { ts.self_node.host_name.clone() };
        return (item(ID_TAILSCALE, title, CheckStatus::Ok, format!("已登录 · {host} ({ip})")), None);
    }
    let state = ts.backend_state.trim();
    match state {
        "NeedsLogin" => (
            item(ID_TAILSCALE, title, CheckStatus::Fail, "需要登录（BackendState = NeedsLogin）"),
            Some("Tailscale 尚未登录：点击任务栏 Tailscale 图标完成登录授权，然后重新自检。".into()),
        ),
        "NeedsMachineAuth" => (
            item(ID_TAILSCALE, title, CheckStatus::Fail, "等待管理员批准本机（NeedsMachineAuth）"),
            Some("请在 Tailscale 管理后台批准本机设备后重新自检。".into()),
        ),
        "Starting" => (
            item(ID_TAILSCALE, title, CheckStatus::Warn, "正在连接（BackendState = Starting）"),
            Some("Tailscale 正在连接控制服务器，请等待数秒后重新自检。".into()),
        ),
        _ => {
            let detail = match (&ts.error, state.is_empty()) {
                (Some(e), _) => format!("不可用：{e}"),
                (None, true) => "不可用".to_string(),
                (None, false) => format!("BackendState = {state}"),
            };
            (
                item(ID_TAILSCALE, title, CheckStatus::Fail, detail),
                Some("Tailscale 未进入 Running：点击「启动远程」或「重启 Tailscale」后重新自检。".into()),
            )
        }
    }
}

fn check_target(sel: &TargetSelection) -> (PreflightItem, Option<String>) {
    let title = "目标设备在线";
    match sel {
        TargetSelection::Unavailable => (item(ID_TARGET, title, CheckStatus::Skip, "Tailscale 未就绪，跳过"), None),
        TargetSelection::NotFound(name) => (
            item(ID_TARGET, title, CheckStatus::Fail, format!("Tailnet 中找不到设备「{name}」")),
            Some("检查设备名 / IP 是否正确，或不指定目标让自检自动选择在线客户端。".into()),
        ),
        TargetSelection::NoOnlineClient => (
            item(ID_TARGET, title, CheckStatus::Warn, format!("暂无在线客户端 · {PENDING_E2E}")),
            Some("在手机上打开 Tailscale 并确认已连接（可切到蜂窝数据模拟外网），然后重新自检完成端到端验证。".into()),
        ),
        TargetSelection::Found { name, ip, online: false, .. } => (
            item(ID_TARGET, title, CheckStatus::Warn, format!("{name} ({ip}) 离线 · {PENDING_E2E}")),
            Some(format!("在 {name} 上打开 Tailscale 并确认已连接，然后重新自检完成端到端验证。")),
        ),
        TargetSelection::Found { name, ip, auto, path_label, .. } => (
            item(
                ID_TARGET,
                title,
                CheckStatus::Ok,
                format!("{name} ({ip}) 在线{} · 当前路径 {path_label}", if *auto { "（自动选择）" } else { "" }),
            ),
            None,
        ),
    }
}

fn check_ping(sel: &TargetSelection, ping: Option<&PingReport>) -> (PreflightItem, Option<String>) {
    let title = "端到端实测";
    if ping_target_of(sel).is_none() {
        return (item(ID_PING, title, CheckStatus::Skip, "目标不在线，跳过 tailscale ping"), None);
    }
    let Some(r) = ping else {
        return (item(ID_PING, title, CheckStatus::Skip, "未执行 tailscale ping"), None);
    };
    if !r.ok {
        let reason = r.error.clone().unwrap_or_else(|| format!("无响应（超时 {} 次）", r.timeouts));
        let hint = r.hint.clone().unwrap_or_else(|| {
            "对端可能刚切换网络：点击「重启 Tailscale」后重新自检；仍失败请到中继页检查中继状态。".into()
        });
        return (item(ID_PING, title, CheckStatus::Fail, format!("tailscale ping 失败：{reason}")), Some(hint));
    }
    let avg = r.avg_ms.map(|v| format!("{v:.1} ms")).unwrap_or_else(|| "-".into());
    let mut detail = format!("路径 {} · 平均 RTT {avg}", r.final_label);
    if r.timeouts > 0 {
        detail.push_str(&format!(" · 超时 {} 次", r.timeouts));
    }
    let last_kind = r.hops.last().map(|h| h.kind);
    match last_kind {
        Some(PathKind::Derp) => (
            item(ID_PING, title, CheckStatus::Warn, detail),
            Some(
                r.hint.clone().unwrap_or_else(|| {
                    "当前经海外 DERP 中继，延迟偏高：到中继页确认中继运行，必要时点「重启 Tailscale」促使重新协商。".into()
                }),
            ),
        ),
        Some(PathKind::Unknown) => (
            item(ID_PING, title, CheckStatus::Warn, detail),
            Some("路径类型无法识别，建议在设备列表中再次「测延迟」确认。".into()),
        ),
        _ if r.timeouts > 0 => (
            item(ID_PING, title, CheckStatus::Warn, detail),
            Some("存在丢包超时：网络可能不稳定，建议出门前再测一次。".into()),
        ),
        _ => (item(ID_PING, title, CheckStatus::Ok, detail), None),
    }
}

/// 纯判定：根据采集结果、目标选择与（可选）ping 报告生成自检报告。
pub fn build_report(inputs: &PreflightInputs, sel: &TargetSelection, ping: Option<PingReport>) -> PreflightReport {
    let mut checks = vec![check_services(&inputs.services, &inputs.engine)];
    match &inputs.engine {
        EngineChecks::Apollo { ports, ports_checked, display } => {
            checks.push(check_ports(ports, *ports_checked));
            checks.push(check_display(display));
        }
        EngineChecks::Osmium { runtime, signaling_registered } => {
            checks.push(check_osmium_profile(runtime));
            let running = service_state(&inputs.services, SERVICE_OSMIUM) == "running";
            let signal = if !running {
                (CheckStatus::Skip, "OsmiumSvc 未运行", None)
            } else if *signaling_registered {
                (CheckStatus::Ok, "服务日志已记录信令注册", None)
            } else {
                (CheckStatus::Fail, "服务日志未确认信令注册",
                 Some("确认 Osmium 无界面进程已启动，再到日志页查看信令连接。".into()))
            };
            checks.push((item("osmium_signaling", "Osmium 信令注册", signal.0, signal.1), signal.2));
        }
    }
    checks.push(check_tailscale(&inputs.tailscale));
    let local_ready = checks.iter().all(|(i, _)| i.status == CheckStatus::Ok);
    checks.push(check_target(sel));
    checks.push(check_ping(sel, ping.as_ref()));
    let overall = checks.iter().map(|(i, _)| i.status).filter(|s| *s != CheckStatus::Skip).max().unwrap_or(CheckStatus::Skip);
    let issue = checks
        .iter()
        .find(|(i, _)| i.status == CheckStatus::Fail)
        .or_else(|| checks.iter().find(|(i, _)| i.status == CheckStatus::Warn));
    let first_issue = issue.map(|(i, _)| i.id.clone());
    let suggestion = issue.and_then(|(_, s)| s.clone());

    let target_offline_only = matches!(sel, TargetSelection::NoOnlineClient | TargetSelection::Found { online: false, .. });
    let headline = match overall {
        CheckStatus::Ok => "链路全绿：本机与外网端到端均已就绪，可以放心出门".to_string(),
        CheckStatus::Fail => {
            let title = issue.map(|(i, _)| i.title.as_str()).unwrap_or("检查项");
            format!("自检未通过：{title}异常")
        }
        _ if local_ready && target_offline_only && first_issue.as_deref() == Some(ID_TARGET) => PENDING_E2E.to_string(),
        _ => {
            let title = issue.map(|(i, _)| i.title.as_str()).unwrap_or("检查项");
            format!("基本可用，但{title}需要留意")
        }
    };

    let target = match sel {
        TargetSelection::Found { name, ip, online, auto, .. } => {
            Some(PreflightTarget { name: name.clone(), ip: ip.clone(), online: *online, auto_selected: *auto })
        }
        _ => None,
    };

    PreflightReport {
        overall,
        headline,
        local_ready,
        items: checks.into_iter().map(|(i, _)| i).collect(),
        first_issue,
        suggestion,
        target,
        ping,
        checked_at_ms: now_ms(),
        elapsed_ms: 0,
    }
}

/// 实际执行自检（阻塞，需在后台线程调用）。服务 / 端口 / Tailscale 三项并行采集。
pub fn run_preflight(cfg: &ConsoleConfig, requested: Option<&str>) -> PreflightReport {
    let start = Instant::now();
    let (services, engine, tailscale) = std::thread::scope(|s| {
        let svc = s.spawn(local_services::query_core_services);
        let ts = s.spawn(|| tailscale_monitor::query_status(cfg));
        let engine = if cfg.active_engine == "osmium" {
            let runtime = local_services::query_osmium_runtime(cfg);
            let log = osmium_log::read_service_report(cfg);
            EngineChecks::Osmium { runtime, signaling_registered: log.summary.signaling_registered }
        } else {
            let display = s.spawn(local_services::query_virtual_display);
            let (ports, ports_checked) = local_services::query_ports();
            EngineChecks::Apollo { ports, ports_checked, display: display.join().unwrap_or_default() }
        };
        (svc.join().unwrap_or_default(), engine, ts.join().unwrap_or_default())
    });
    let inputs = PreflightInputs { services, engine, tailscale };
    let sel = select_target(&inputs.tailscale, requested);
    let ping = ping_target_of(&sel).map(|ip| tailscale_monitor::tailscale_ping(cfg, &ip));
    let mut report = build_report(&inputs, &sel, ping);
    report.elapsed_ms = start.elapsed().as_millis() as u64;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_services::STREAM_PORTS;
    use crate::tailscale_monitor::{PathInfo, PingHop, SelfInfo};

    fn svc(name: &str, state: &str) -> ServiceInfo {
        ServiceInfo { name: name.into(), label: name.into(), exists: state != "not_found", state: state.into(), ..Default::default() }
    }

    fn ports(listening: bool) -> Vec<PortInfo> {
        STREAM_PORTS.iter().map(|p| PortInfo { port: *p, listening, pid: listening.then_some(1234) }).collect()
    }

    fn peer(name: &str, ip: &str, online: bool, relay: bool) -> PeerInfo {
        PeerInfo {
            id: name.into(),
            host_name: name.into(),
            short_name: name.into(),
            os: "android".into(),
            ips: vec![ip.into()],
            online,
            active: false,
            cur_addr: String::new(),
            peer_relay: String::new(),
            relay: "hkg".into(),
            rx_bytes: 0,
            tx_bytes: 0,
            key_expiry: None,
            last_seen: String::new(),
            path: PathInfo { kind: if online { PathKind::Idle } else { PathKind::Offline }, label: "空闲".into(), detail: String::new(), hits_aliyun: false },
            is_relay_node: relay,
        }
    }

    fn ts_running(peers: Vec<PeerInfo>) -> TailscaleStatus {
        TailscaleStatus {
            available: true,
            backend_state: "Running".into(),
            self_node: SelfInfo { host_name: "desktop".into(), ips: vec!["100.64.0.1".into()], ..Default::default() },
            peers,
            ..Default::default()
        }
    }

    fn inputs(apollo: &str, ts_svc: &str, listening: bool, ts: TailscaleStatus) -> PreflightInputs {
        PreflightInputs {
            services: vec![svc(SERVICE_APOLLO, apollo), svc(SERVICE_TAILSCALE, ts_svc), svc(SERVICE_OSMIUM, "not_found")],
            engine: EngineChecks::Apollo {
                ports: ports(listening), ports_checked: true,
                display: DeviceInfo { found: true, ok: true, ..Default::default() },
            },
            tailscale: ts,
        }
    }

    fn ping_ok(kind: PathKind, label: &str) -> PingReport {
        PingReport {
            target: "100.64.0.2".into(),
            ok: true,
            hops: vec![PingHop { via: "x".into(), kind, label: label.into(), ms: 18.0 }],
            avg_ms: Some(18.0),
            min_ms: Some(18.0),
            max_ms: Some(18.0),
            final_label: label.into(),
            ..Default::default()
        }
    }

    fn status_of(r: &PreflightReport, id: &str) -> CheckStatus {
        r.items.iter().find(|i| i.id == id).unwrap().status
    }

    #[test]
    fn concurrent_engines_never_pass_preflight() {
        let services = [SERVICE_APOLLO, SERVICE_OSMIUM, SERVICE_TAILSCALE].map(|name| {
            ServiceInfo { start_type: "manual".into(), ..svc(name, "running") }
        });
        for engine in [
            EngineChecks::Apollo { ports: ports(true), ports_checked: true, display: Default::default() },
            EngineChecks::Osmium { runtime: Default::default(), signaling_registered: true },
        ] {
            assert_eq!(check_services(&services, &engine).0.status, CheckStatus::Fail);
        }
    }

    #[test]
    fn services_stopped_fails_first_with_start_hint() {
        let ts = TailscaleStatus { available: false, backend_state: "Stopped".into(), error: Some("Tailscale 服务未运行".into()), ..Default::default() };
        let inp = inputs("stopped", "stopped", false, ts);
        let sel = select_target(&inp.tailscale, None);
        assert_eq!(sel, TargetSelection::Unavailable);
        let r = build_report(&inp, &sel, None);
        assert_eq!(r.overall, CheckStatus::Fail);
        assert_eq!(r.first_issue.as_deref(), Some(ID_SERVICES));
        assert!(r.suggestion.as_deref().unwrap().contains("启动远程"));
        assert!(!r.local_ready);
        assert_eq!(status_of(&r, ID_TARGET), CheckStatus::Skip);
        assert_eq!(status_of(&r, ID_PING), CheckStatus::Skip);
        assert_eq!(r.items.len(), 6);
    }

    #[test]
    fn needs_login_is_reported() {
        let ts = TailscaleStatus { available: true, backend_state: "NeedsLogin".into(), ..Default::default() };
        let inp = inputs("running", "running", true, ts);
        let sel = select_target(&inp.tailscale, None);
        let r = build_report(&inp, &sel, None);
        assert_eq!(r.overall, CheckStatus::Fail);
        assert_eq!(r.first_issue.as_deref(), Some(ID_TAILSCALE));
        assert_eq!(status_of(&r, ID_SERVICES), CheckStatus::Ok);
        assert_eq!(status_of(&r, ID_PORTS), CheckStatus::Ok);
        assert!(r.items.iter().any(|i| i.id == ID_TAILSCALE && i.detail.contains("NeedsLogin")));
        assert!(r.suggestion.as_deref().unwrap().contains("登录"));
    }

    #[test]
    fn ports_not_listening_fails() {
        let mut inp = inputs("running", "running", true, ts_running(vec![]));
        let EngineChecks::Apollo { ports, .. } = &mut inp.engine else { unreachable!() };
        ports[1].listening = false;
        let sel = select_target(&inp.tailscale, None);
        let r = build_report(&inp, &sel, None);
        assert_eq!(r.overall, CheckStatus::Fail);
        assert_eq!(r.first_issue.as_deref(), Some(ID_PORTS));
        assert!(r.items[1].detail.contains("47989"));
        assert!(r.items[1].detail.contains("3/4"));
        // 端口查询失败只告警，不误判为未监听
        let EngineChecks::Apollo { ports_checked, .. } = &mut inp.engine else { unreachable!() };
        *ports_checked = false;
        let r = build_report(&inp, &sel, None);
        assert_eq!(status_of(&r, ID_PORTS), CheckStatus::Warn);
    }

    #[test]
    fn phone_offline_means_local_ready_pending_e2e() {
        let ts = ts_running(vec![peer("relay-node", "100.64.0.9", true, true), peer("phone", "100.64.0.2", false, false)]);
        let inp = inputs("running", "running", true, ts);
        // 自动选择：中继节点不算客户端，手机离线 → 无在线客户端
        let sel = select_target(&inp.tailscale, None);
        assert_eq!(sel, TargetSelection::NoOnlineClient);
        assert_eq!(ping_target_of(&sel), None);
        let r = build_report(&inp, &sel, None);
        assert_eq!(r.overall, CheckStatus::Warn);
        assert!(r.local_ready);
        assert_eq!(r.headline, PENDING_E2E);
        assert!(r.items.iter().any(|i| i.id == ID_TARGET && i.detail.contains(PENDING_E2E)));
        assert_eq!(status_of(&r, ID_PING), CheckStatus::Skip);
        // 指定离线设备同样“本机就绪待验证”
        let sel = select_target(&inp.tailscale, Some("PHONE"));
        assert!(matches!(sel, TargetSelection::Found { online: false, .. }));
        let r = build_report(&inp, &sel, None);
        assert_eq!(r.headline, PENDING_E2E);
        // 指定不存在设备 → 失败
        let sel = select_target(&inp.tailscale, Some("nope"));
        let r = build_report(&inp, &sel, None);
        assert_eq!(r.first_issue.as_deref(), Some(ID_TARGET));
        assert_eq!(r.overall, CheckStatus::Fail);
    }

    #[test]
    fn end_to_end_all_green() {
        let ts = ts_running(vec![peer("relay-node", "100.64.0.9", true, true), peer("phone", "100.64.0.2", true, false)]);
        let inp = inputs("running", "running", true, ts);
        let sel = select_target(&inp.tailscale, None);
        assert_eq!(ping_target_of(&sel).as_deref(), Some("100.64.0.2"));
        let r = build_report(&inp, &sel, Some(ping_ok(PathKind::PeerRelay, "云端中继 203.0.113.20:40000")));
        assert_eq!(r.overall, CheckStatus::Ok);
        assert!(r.local_ready);
        assert!(r.first_issue.is_none() && r.suggestion.is_none());
        assert!(r.items.iter().all(|i| i.status == CheckStatus::Ok));
        assert!(r.items.iter().any(|i| i.id == ID_PING && i.detail.contains("云端中继") && i.detail.contains("18.0 ms")));
        let t = r.target.unwrap();
        assert!(t.auto_selected && t.online);
        assert!(r.headline.contains("全绿"));
    }

    #[test]
    fn derp_or_failed_ping_is_flagged() {
        let ts = ts_running(vec![peer("phone", "100.64.0.2", true, false)]);
        let inp = inputs("running", "running", true, ts);
        let sel = select_target(&inp.tailscale, Some("100.64.0.2"));
        let r = build_report(&inp, &sel, Some(ping_ok(PathKind::Derp, "海外 DERP（香港）")));
        assert_eq!(r.overall, CheckStatus::Warn);
        assert_eq!(r.first_issue.as_deref(), Some(ID_PING));
        let failed = PingReport { target: "100.64.0.2".into(), timeouts: 5, ..Default::default() };
        let r = build_report(&inp, &sel, Some(failed));
        assert_eq!(r.overall, CheckStatus::Fail);
        assert!(r.suggestion.as_deref().unwrap().contains("重启 Tailscale"));
    }

    #[test]
    fn osmium_checks_profile_signal_and_manual_without_apollo_ports() {
        let mut inp = inputs("stopped", "running", false, ts_running(Vec::new()));
        inp.services[2] = svc(SERVICE_OSMIUM, "running");
        for svc in &mut inp.services {
            svc.start_type = "manual".into();
        }
        let runtime = OsmiumRuntimeInfo { service_auto_start: Some(true), service_profile_ready: true, ..Default::default() };
        inp.engine = EngineChecks::Osmium { runtime: runtime.clone(), signaling_registered: true };
        let sel = select_target(&inp.tailscale, None);
        let ready = build_report(&inp, &sel, None);
        assert!(ready.local_ready);
        assert!(!ready.items.iter().any(|i| i.id == ID_PORTS || i.id == "virtual_display"));

        inp.engine = EngineChecks::Osmium { runtime: runtime.clone(), signaling_registered: false };
        assert_eq!(build_report(&inp, &sel, None).first_issue.as_deref(), Some("osmium_signaling"));
        inp.engine = EngineChecks::Osmium {
            runtime: OsmiumRuntimeInfo { service_profile_ready: false, ..runtime },
            signaling_registered: true,
        };
        assert_eq!(build_report(&inp, &sel, None).first_issue.as_deref(), Some("osmium_profile"));
        inp.services[1].start_type = "auto".into();
        assert_eq!(build_report(&inp, &sel, None).first_issue.as_deref(), Some(ID_SERVICES));
    }

    #[test]
    fn status_serializes_lowercase() {
        assert_eq!(serde_json::to_string(&CheckStatus::Warn).unwrap(), "\"warn\"");
        assert_eq!(serde_json::to_string(&CheckStatus::Skip).unwrap(), "\"skip\"");
    }
}
