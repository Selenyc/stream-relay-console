//! Osmium 服务 / 桌面日志的共享只读增量解析。
use crate::apollo_log::LogLine;
use crate::config_store::ConsoleConfig;
use crate::tailscale_monitor::{addr_kind, split_host};
use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime, Utc};
use regex::Regex;
use serde::Serialize;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const TAIL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LINES: usize = 1000;
const MAX_ISSUES: usize = 20;
pub const DEFAULT_MAX_LINES: usize = 150;

static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{2}:\d{2}:\d{2}\.\d{3}) \[(INFO|WARN|ERROR|NATIVE)\] (.*)$").unwrap()
});
static DIRECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(LAN-IPv4|IPv4 P2P|IPv6) Direct established with (\S+)").unwrap()
});
static ENCODER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"HostVideoEncoder initialized: (\S+) \(([^,]+), gpu=(.+?), (\d+x\d+) @ (\d+)fps, (\d+) kbps\b").unwrap()
});
static TIMING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Host video timing \([^,]+, route=\d+, eff=(\d+)kbps, cong=(\d+)\):.*?\bencoded=([\d.]+) fps,.*?\bloss=([\d.]+)%,.*?\bconvert\+encode=([\d.]+)/[\d.]+ ms, send=([\d.]+)/[\d.]+ ms").unwrap()
});

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsmiumRoute {
    pub kind: &'static str,
    pub label: &'static str,
    pub endpoint: Option<String>,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsmiumEncoder {
    pub name: String,
    pub codec: String,
    pub gpu: String,
    pub resolution: String,
    pub target_fps: u32,
    pub target_kbps: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsmiumTiming {
    pub eff_kbps: u32,
    pub encoded_fps: f64,
    pub loss_pct: f64,
    pub encode_ms: f64,
    pub send_ms: f64,
    pub congestion_level: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsmiumSummary {
    pub signaling_registered: bool,
    pub account_authenticated: bool,
    pub latest_route: Option<OsmiumRoute>,
    pub encoder: Option<OsmiumEncoder>,
    pub latest_timing: Option<OsmiumTiming>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsmiumLogReport {
    pub source: &'static str,
    pub path: Option<PathBuf>,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub error: Option<String>,
    #[serde(flatten)]
    pub summary: OsmiumSummary,
    pub warnings: Vec<LogLine>,
    pub errors: Vec<LogLine>,
    pub filtered_diag_count: u64,
    pub lines: Vec<LogLine>,
}

fn direct_route(kind: &str, endpoint: &str, timestamp: &str) -> OsmiumRoute {
    let ip = split_host(endpoint);
    let (kind, label) = match (kind, ip) {
        ("LAN-IPv4", Some(IpAddr::V4(_))) => ("lan4", "局域网直连"),
        (_, Some(IpAddr::V4(v4))) if addr_kind(&v4.into()) == "cgnat" => ("vpn4", "Tailscale 中继 (vpn4)"),
        (_, Some(IpAddr::V6(v6))) if v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] => ("vpn6", "Tailscale 中继 (vpn6)"),
        (_, Some(IpAddr::V4(_))) => ("pub4", "公网 IPv4 直连"),
        (_, Some(IpAddr::V6(_))) => ("pub6", "公网 IPv6 直连"),
        _ => ("unknown", "未知路径"),
    };
    let endpoint = ip.map(|ip| match addr_kind(&ip) {
        "lan" | "cgnat" => ip.to_string(),
        _ => "已脱敏".into(),
    });
    OsmiumRoute { kind, label, endpoint, timestamp: timestamp.into() }
}

fn encoder(text: &str) -> Option<OsmiumEncoder> {
    let c = ENCODER.captures(text)?;
    Some(OsmiumEncoder {
        name: c[1].into(), codec: c[2].into(), gpu: c[3].into(), resolution: c[4].into(),
        target_fps: c[5].parse().ok()?, target_kbps: c[6].parse().ok()?,
    })
}

fn timing(text: &str) -> Option<OsmiumTiming> {
    let c = TIMING.captures(text)?;
    Some(OsmiumTiming {
        eff_kbps: c[1].parse().ok()?, congestion_level: c[2].parse().ok()?,
        encoded_fps: c[3].parse().ok()?, loss_pct: c[4].parse().ok()?,
        encode_ms: c[5].parse().ok()?, send_ms: c[6].parse().ok()?,
    })
}

struct ParsedLog {
    summary: OsmiumSummary,
    date: NaiveDate,
    previous_time: Option<NaiveTime>,
    previous_send_failure: bool,
    raw: VecDeque<LogLine>,
    visible: VecDeque<LogLine>,
    warnings: VecDeque<LogLine>,
    errors: VecDeque<LogLine>,
    filtered: u64,
}

fn push_recent<T>(queue: &mut VecDeque<T>, item: T, limit: usize) {
    if queue.len() == limit {
        queue.pop_front();
    }
    queue.push_back(item);
}

fn times_in_order(previous: NaiveTime, current: NaiveTime) -> bool {
    (previous - current).num_hours() < 12
}

impl ParsedLog {
    fn new(date: NaiveDate) -> Self {
        Self {
            summary: OsmiumSummary::default(), date, previous_time: None, previous_send_failure: false,
            raw: VecDeque::new(), visible: VecDeque::new(), warnings: VecDeque::new(),
            errors: VecDeque::new(), filtered: 0,
        }
    }

    fn parse_line(&mut self, raw: &str) {
        let parsed = LINE.captures(raw);
        let (ts, level, text) = if let Some(c) = parsed.as_ref() {
            let time = NaiveTime::parse_from_str(&c[1], "%H:%M:%S%.3f").ok();
            let ts = time.map(|time| {
                if self.previous_time.is_some_and(|previous| !times_in_order(previous, time)) {
                    self.date = self.date.succ_opt().unwrap_or(self.date);
                }
                self.previous_time = Some(time);
                self.date.and_time(time).format("%Y-%m-%d %H:%M:%S%.3f").to_string()
            });
            let text = c.get(3).unwrap().as_str();
            let level = match &c[2] {
                "ERROR" => "error",
                "WARN" => "warning",
                "NATIVE" if text.starts_with("[Osmium/ERROR]") => "error",
                "NATIVE" if text.starts_with("[Osmium/WARN]") => "warning",
                "NATIVE" => "native",
                _ => "info",
            };
            (ts, level, text)
        } else {
            (None, "cont", raw)
        };

        let mut highlight = match level {
            "warning" | "error" => Some(level),
            _ => None,
        };
        if let Some(ts) = ts.as_deref() {
            if text.starts_with("Registered on signaling server as ") {
                self.summary.signaling_registered = true;
                self.summary.account_authenticated = text.contains("accountAuthenticated=True");
            } else if text.starts_with("Signaling auth updated ") {
                self.summary.account_authenticated = text.contains("accountAuthenticated=True");
            } else if text.starts_with("Signaling connection closed") {
                self.summary.signaling_registered = false;
                self.summary.account_authenticated = false;
            }
            if let Some(c) = DIRECT.captures(text) {
                self.summary.latest_route = Some(direct_route(&c[1], &c[2], ts));
                highlight = Some("connect");
            } else if text.contains("switched to Cloud Relay") || text.contains("CloudRelayTransport connected") {
                self.summary.latest_route = Some(OsmiumRoute {
                    kind: "relay", label: "官方云中继", endpoint: None, timestamp: ts.into(),
                });
                highlight = Some("warning");
            }
            if let Some(next) = encoder(text) {
                self.summary.encoder = Some(next);
                self.summary.latest_timing = None;
            }
            if let Some(next) = timing(text) {
                self.summary.latest_timing = Some(next);
                highlight = Some("bitrate");
            }
        }

        let line = LogLine { ts, level: level.into(), text: text.into(), highlight: highlight.map(str::to_string) };
        let failed_send = text.contains("OsmiumTransport RawSendTo failed");
        let filtered = text.contains("[diag] capture calls=") || (failed_send && self.previous_send_failure);
        self.previous_send_failure = failed_send;
        if filtered {
            self.filtered += 1;
        } else {
            if level == "warning" {
                push_recent(&mut self.warnings, line.clone(), MAX_ISSUES);
            } else if level == "error" {
                push_recent(&mut self.errors, line.clone(), MAX_ISSUES);
            }
            push_recent(&mut self.visible, line.clone(), MAX_LINES);
        }
        push_recent(&mut self.raw, line, MAX_LINES);
    }
}

#[derive(Debug)]
struct Candidate {
    path: PathBuf,
    source: &'static str,
    modified: SystemTime,
    len: u64,
    created: Option<SystemTime>,
    handle: File,
}

fn file_epoch(path: &Path) -> Option<i64> {
    path.file_name()?.to_str()?.strip_prefix("Osmium-")?.strip_suffix(".log")?.parse().ok()
}

fn latest_log(dirs: &[(PathBuf, &'static str)]) -> Option<Candidate> {
    dirs.iter()
        .flat_map(|(dir, source)| fs::read_dir(dir).into_iter().flatten().flatten().map(move |e| (e, *source)))
        .filter_map(|(entry, source)| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !name.starts_with("Osmium-") || !name.ends_with(".log") {
                return None;
            }
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            // Windows 目录枚举返回的大小可能滞后于仍打开的写入句柄。
            let handle = File::open(&path).ok()?;
            let meta = handle.metadata().ok()?;
            Some(Candidate {
                path, source, modified: meta.modified().unwrap_or(UNIX_EPOCH),
                len: meta.len(), created: meta.created().ok(), handle,
            })
        })
        .max_by(|a, b| (a.modified, a.path.file_name(), a.source).cmp(&(b.modified, b.path.file_name(), b.source)))
}

fn local_date(time: SystemTime) -> NaiveDate {
    DateTime::<Local>::from(time).date_naive()
}

// 文件尾部被截取时，以修改日为终点向前数跨午夜次数；完整文件由文件名确定起始日。
fn start_date(file: &Candidate, lines: &str, truncated: bool) -> NaiveDate {
    let modified = local_date(file.modified);
    if !truncated {
        return file_epoch(&file.path).and_then(|epoch| DateTime::<Utc>::from_timestamp(epoch, 0))
            .map(|dt| dt.with_timezone(&Local).date_naive()).unwrap_or(modified);
    }
    let mut previous = None;
    let mut days = 0;
    for time in lines.lines().filter_map(|l| NaiveTime::parse_from_str(l.get(..12)?, "%H:%M:%S%.3f").ok()) {
        if previous.is_some_and(|p| !times_in_order(p, time)) {
            days += 1;
        }
        previous = Some(time);
    }
    modified.checked_sub_days(Days::new(days)).unwrap_or(modified)
}

struct CachedLog {
    path: PathBuf,
    created: Option<SystemTime>,
    modified: SystemTime,
    observed_len: u64,
    offset: u64,
    parsed: ParsedLog,
}

static SERVICE_CACHE: Mutex<Option<CachedLog>> = Mutex::new(None);
static UI_CACHE: Mutex<Option<CachedLog>> = Mutex::new(None);

fn refresh(cache: &mut Option<CachedLog>, file: &Candidate) -> io::Result<()> {
    let reuse = cache.as_ref().is_some_and(|c| c.path == file.path && c.created == file.created
        && file.len >= c.observed_len && (file.len > c.observed_len || c.modified == file.modified)
        && file.len - c.offset <= TAIL_BYTES);
    if reuse && cache.as_ref().is_some_and(|c| c.observed_len == file.len) {
        return Ok(());
    }
    let start = if reuse { cache.as_ref().unwrap().offset } else { file.len.saturating_sub(TAIL_BYTES) };
    let truncated = !reuse && start != 0;
    let mut reader = &file.handle;
    let partial_first = if truncated {
        reader.seek(SeekFrom::Start(start - 1))?;
        let mut previous = [0];
        reader.read_exact(&mut previous)?;
        previous[0] != b'\n'
    } else {
        reader.seek(SeekFrom::Start(start))?;
        false
    };
    let mut bytes = Vec::new();
    reader.take(file.len - start).read_to_end(&mut bytes)?;
    // 下次刷新从未写完的一行开始；截尾时跳过开头半行。
    let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let first = if partial_first { bytes[..end].iter().position(|&b| b == b'\n').map_or(end, |i| i + 1) } else { 0 };
    let text = String::from_utf8_lossy(&bytes[first..end]);
    if !reuse {
        *cache = Some(CachedLog {
            path: file.path.clone(), created: file.created, modified: file.modified,
            observed_len: 0, offset: 0, parsed: ParsedLog::new(start_date(file, &text, truncated)),
        });
    }
    let cache = cache.as_mut().unwrap();
    for line in text.trim_start_matches('\u{feff}').lines() {
        cache.parsed.parse_line(line);
    }
    cache.offset = start + end as u64;
    cache.observed_len = file.len;
    cache.modified = file.modified;
    Ok(())
}

fn report_from(dirs: &[(PathBuf, &'static str)], max_lines: usize, include_raw: bool) -> OsmiumLogReport {
    let mut report = OsmiumLogReport {
        source: "none", path: None, size_bytes: 0, modified_ms: 0, error: None,
        summary: OsmiumSummary::default(), warnings: Vec::new(), errors: Vec::new(),
        filtered_diag_count: 0, lines: Vec::new(),
    };
    let Some(file) = latest_log(dirs) else {
        report.error = Some("未找到 Osmium 日志".into());
        return report;
    };
    report.source = file.source;
    report.path = Some(file.path.clone());
    report.size_bytes = file.len;
    report.modified_ms = file.modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;

    let cache = if file.source == "service" { &SERVICE_CACHE } else { &UI_CACHE };
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = refresh(&mut cache, &file) {
        report.error = Some(format!("读取 Osmium 日志失败：{e}"));
        return report;
    }
    let parsed = &cache.as_ref().unwrap().parsed;
    report.summary = parsed.summary.clone();
    report.warnings = parsed.warnings.iter().cloned().collect();
    report.errors = parsed.errors.iter().cloned().collect();
    report.filtered_diag_count = parsed.filtered;
    let lines = if include_raw { &parsed.raw } else { &parsed.visible };
    report.lines = lines.iter().skip(lines.len().saturating_sub(max_lines.clamp(1, MAX_LINES))).cloned().collect();
    report
}

fn service_dir(cfg: &ConsoleConfig) -> (PathBuf, &'static str) {
    #[cfg(windows)]
    if cfg.osmium_service_log_dir == ConsoleConfig::default().osmium_service_log_dir {
        use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
        if let Ok(dir) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Osmium")
            .and_then(|key| key.get_value::<String, _>("ServiceDataDir"))
        {
            if !dir.trim().is_empty() {
                return (PathBuf::from(dir).join("logs"), "service");
            }
        }
    }
    (PathBuf::from(&cfg.osmium_service_log_dir), "service")
}

pub fn read_service_report(cfg: &ConsoleConfig) -> OsmiumLogReport {
    report_from(&[service_dir(cfg)], 1, false)
}

pub fn read_report(cfg: &ConsoleConfig, max_lines: usize, include_raw: bool) -> OsmiumLogReport {
    let mut dirs = vec![service_dir(cfg)];
    let ui_dir = if cfg.osmium_ui_log_dir.is_empty() {
        std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Osmium").join("logs"))
    } else {
        Some(PathBuf::from(&cfg.osmium_ui_log_dir))
    };
    if let Some(dir) = ui_dir {
        dirs.push((dir, "ui"));
    }
    report_from(&dirs, max_lines, include_raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    #[test]
    fn service_view_ignores_newer_desktop_registration() {
        let dir = tempfile::tempdir().unwrap();
        let ui = dir.path().join("ui");
        fs::create_dir(&ui).unwrap();
        let service = dir.path().join("Osmium-1.log");
        fs::write(&service, "10:00:00.000 [INFO] Signaling connection closed\n").unwrap();
        File::options().write(true).open(&service).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        fs::write(ui.join("Osmium-2.log"), "11:00:00.000 [INFO] Registered on signaling server as test\n").unwrap();
        let cfg = ConsoleConfig {
            osmium_service_log_dir: dir.path().display().to_string(),
            osmium_ui_log_dir: ui.display().to_string(),
            ..Default::default()
        };
        assert!(read_report(&cfg, 1, false).summary.signaling_registered);
        assert!(!read_service_report(&cfg).summary.signaling_registered);
    }

    #[test]
    fn tail_window_keeps_first_line_when_aligned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Osmium-1.log");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"discard\n").unwrap();
        let signal = b"10:00:00.000 [INFO] Registered on signaling server as test (accountAuthenticated=True)\n";
        file.write_all(signal).unwrap();
        file.set_len(8 + TAIL_BYTES).unwrap();
        drop(file);
        let report = report_from(&[(dir.path().to_owned(), "service")], 1, false);
        assert!(report.summary.signaling_registered);
    }

    #[test]
    fn parses_actual_osmium_samples_and_filters_noise() {
        let mut log = ParsedLog::new(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        for line in [
            "16:09:30.183 [INFO] Capabilities: HWDecode=True (D3D11VA Hardware Decoder), HWEncode=True (hevc_nvenc)",
            "16:09:31.361 [INFO] Registered on signaling server as 123456789 (accountAuthenticated=False, STUN stun.cloudflare.com:3478)",
            "16:09:31.737 [INFO] Signaling auth updated (accountAuthenticated=True)",
            "16:32:01.972 [NATIVE] [Osmium/INFO] HostVideoEncoder initialized: hevc_nvenc (HEVC, gpu=NVIDIA GeForce GPU, 3840x2160 @ 120fps, 113000 kbps, vbv=137500B, wan=1, hdr=0, pq=0, yuv444=0, D3D11 input=1)",
            "16:32:04.123 [NATIVE] [Osmium/WARN] Congestion control (severe: rtt=633ms base=100ms loss=0.2%): bitrate -> 73450 kbps",
            "16:32:06.972 [NATIVE] [Osmium/INFO] Host video timing (hevc_nvenc, route=3, eff=73450kbps, cong=2): target=120 fps, fresh=8.6 fps, encoded=33.4 fps, idr=2, nackRetx=0, fec=1/1480 (on/parity), loss=0.0%, maxFrame=171119B, maxKey=171119B, capture=13.87/34.08 ms, convert+encode=2.28/7.76 ms, send=13.43/80.24 ms (avg/max)",
            "16:32:07.000 [INFO] [diag] capture calls=80",
            "16:32:07.001 [WARN] OsmiumTransport RawSendTo failed",
            "16:32:07.002 [WARN] OsmiumTransport RawSendTo failed",
            "16:32:07.003 [ERROR] Host failed both direct P2P and Cloud Relay for 987654321",
        ] {
            log.parse_line(line);
        }
        assert!(log.summary.signaling_registered && log.summary.account_authenticated);
        let enc = log.summary.encoder.unwrap();
        assert_eq!((enc.codec.as_str(), enc.gpu.as_str(), enc.resolution.as_str(), enc.target_fps, enc.target_kbps),
                   ("HEVC", "NVIDIA GeForce GPU", "3840x2160", 120, 113000));
        let t = log.summary.latest_timing.unwrap();
        assert_eq!((t.eff_kbps, t.encoded_fps, t.loss_pct, t.encode_ms, t.send_ms, t.congestion_level),
                   (73450, 33.4, 0.0, 2.28, 13.43, 2));
        assert_eq!((log.filtered, log.raw.len(), log.visible.len(), log.warnings.len(), log.errors.len()), (2, 10, 8, 2, 1));
    }

    #[test]
    fn classifies_routes_from_endpoint_and_masks_public_addresses() {
        let mut log = ParsedLog::new(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap());
        for (event, kind, endpoint) in [
            ("LAN-IPv4 Direct established with 192.168.1.51:49437", "lan4", Some("192.168.1.51")),
            ("IPv4 P2P Direct established with [fd7a:115c:a1e0::1]:58592", "vpn6", Some("fd7a:115c:a1e0::1")),
            ("IPv4 P2P Direct established with 100.64.0.10:47743", "vpn4", Some("100.64.0.10")),
            ("IPv4 P2P Direct established with 8.8.8.8:11", "pub4", Some("已脱敏")),
            ("IPv6 Direct established with [2001:db8:1234::abcd]:1234", "pub6", Some("已脱敏")),
            ("IPv6 Direct established with malformed", "unknown", None),
            ("OsmiumTransport switched to Cloud Relay (WSS) mode", "relay", None),
            ("CloudRelayTransport connected (host): WSS", "relay", None),
        ] {
            log.parse_line(&format!("16:32:01.739 [NATIVE] [Osmium/INFO] {event}"));
            let route = log.summary.latest_route.as_ref().unwrap();
            assert_eq!((route.kind, route.endpoint.as_deref()), (kind, endpoint));
        }
    }

    #[test]
    fn latest_file_and_incremental_midnight_with_partial_line() {
        let dir = tempfile::tempdir().unwrap();
        let service = dir.path().join("service");
        fs::create_dir(&service).unwrap();
        let ui = dir.path().join("ui");
        fs::create_dir(&ui).unwrap();
        let start = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap().and_hms_opt(23, 59, 58).unwrap();
        let epoch = start.and_local_timezone(Local).single().unwrap().timestamp();
        let path = service.join(format!("Osmium-{epoch}.log"));
        let old = ui.join(format!("Osmium-{}.log", epoch - 1));
        fs::write(&old, "older\n").unwrap();
        let mut file = File::create(&path).unwrap();
        file.write_all(b"23:59:59.000 [INFO] Registered on signaling server as 123456789 (accountAuthenticated=True)\n00:00:01.000 [NATIVE] [Osmium/INFO] LAN-IPv4 Direct established with ").unwrap();
        let modified = SystemTime::now();
        file.set_modified(modified).unwrap();
        File::options().write(true).open(&old).unwrap().set_modified(modified - Duration::from_secs(10)).unwrap();
        let dirs = [(service, "service"), (ui, "ui")];
        let first = report_from(&dirs, 10, false);
        assert_eq!(first.source, "service");
        assert!(first.summary.signaling_registered && first.summary.latest_route.is_none());
        file.write_all(b"192.168.1.51:49437\n00:00:01.010 [INFO] \xff\n").unwrap();
        let next = report_from(&dirs, 1, false);
        assert_eq!(next.lines.len(), 1);
        assert!(next.lines[0].text.contains('\u{fffd}'), "{next:?}");
        assert_eq!(next.summary.latest_route.unwrap().timestamp, "2026-12-03 00:00:01.000");
        assert!(next.summary.account_authenticated);
        File::options().write(true).open(&old).unwrap().set_modified(modified + Duration::from_secs(10)).unwrap();
        assert_eq!(report_from(&dirs, 10, true).source, "ui");
    }
}
