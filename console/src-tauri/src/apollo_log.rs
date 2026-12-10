//! Apollo `sunshine.log` 只读解析：UTF-8 / GBK 混合编码安全解码、去噪、最新会话摘要提取。

use crate::proc_util::decode_line;
use regex::Regex;
use serde::Serialize;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// 最多读取文件末尾 2 MiB，避免日志膨胀时卡顿。
const MAX_TAIL_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_MAX_LINES: usize = 150;

/// 刷屏的色彩元数据行关键字。
pub const NOISE_KEYWORDS: [&str; 5] = ["Color coding", "Color range", "dynamicRange", "Primary", "Luminance"];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub ts: Option<String>,
    /// info / warning / error / fatal / debug / verbose / cont（多行续行）
    pub level: String,
    pub text: String,
    /// error / connect / bitrate / virtual
    pub highlight: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub apollo_version: Option<String>,
    pub app_name: Option<String>,
    pub client_name: Option<String>,
    pub requested_resolution: Option<String>,
    pub requested_fps: Option<u32>,
    pub capture_fps: Option<u32>,
    pub desktop_resolution: Option<String>,
    pub client_bitrate_kbps: Option<u32>,
    pub host_bitrate_kbps: Option<u32>,
    pub bitrate_note: Option<String>,
    pub encoder: Option<String>,
    pub encoder_detail: Option<String>,
    pub connected: bool,
    /// streaming / paused / idle
    pub session_state: String,
    pub connected_since: Option<String>,
    pub last_disconnect_at: Option<String>,
    pub last_event_at: Option<String>,
    pub sessions_started: u32,
    pub recent_errors: u32,
    pub total_errors: u32,
    pub recent_error_samples: Vec<String>,
    pub virtual_display: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApolloLogReport {
    pub path: String,
    pub exists: bool,
    pub size_bytes: u64,
    pub modified_ms: Option<u64>,
    pub truncated: bool,
    pub summary: SessionSummary,
    pub lines: Vec<LogLine>,
    pub scanned_lines: usize,
    pub filtered_noise: usize,
    pub error: Option<String>,
}

static LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)?)\]:\s*(Info|Warning|Error|Fatal|Debug|Verbose):\s?(.*)$")
        .expect("line regex")
});
static DISPLAY_MODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Display mode for client \[([^\]]*)\] requested to \[(\d+)x(\d+)x(\d+)\]").expect("mode regex")
});
static CLIENT_BITRATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Client Requested bitrate is \[(\d+)\s*kbps\]").expect("cb regex"));
static HOST_BITRATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Host Streaming bitrate is \[(\d+)\s*kbps\]").expect("hb regex"));
static APP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:Session (resuming|starting|pausing) for app|Launching app|Executing app|for app) \[([^\]]+)\]")
        .expect("app regex")
});
static ENCODER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Creating encoder \[([^\]]+)\]").expect("enc regex"));
static NVENC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"created encoder (.+)$").expect("nvenc regex"));
static FPS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Requested frame rate \[(\d+)fps\]").expect("fps regex"));
static DESKTOP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Desktop resolution \[(\d+x\d+)\]").expect("desk regex"));
static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Apollo version:\s*([0-9][0-9A-Za-z.\-]*)").expect("ver regex"));
static VDISPLAY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Virtual Display created at (.+)$").expect("vd regex"));

pub fn is_noise(text: &str) -> bool {
    NOISE_KEYWORDS.iter().any(|k| text.contains(k))
}

fn is_punctuation_only(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().all(|c| matches!(c, '{' | '}' | '[' | ']' | ',' | ' '))
}

fn highlight_of(level: &str, text: &str) -> Option<String> {
    if level == "error" || level == "fatal" {
        return Some("error".into());
    }
    if text.contains("CLIENT CONNECTED") || text.contains("CLIENT DISCONNECTED") {
        return Some("connect".into());
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("bitrate") {
        return Some("bitrate".into());
    }
    if lower.contains("virtual display") {
        return Some("virtual".into());
    }
    if level == "warning" {
        return Some("warning".into());
    }
    None
}

/// 把原始字节解码为行（逐行 UTF-8 / GBK 判定，去除 `\r`）。
pub fn decode_lines(bytes: &[u8]) -> Vec<String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    bytes
        .split(|b| *b == b'\n')
        .map(|raw| {
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            decode_line(raw)
        })
        .collect()
}

fn bitrate_note(client: Option<u32>, host: Option<u32>) -> Option<String> {
    let mut notes: Vec<String> = Vec::new();
    if let (Some(c), Some(h)) = (client, host) {
        if c > 0 && h < c {
            let ratio = h as f64 / c as f64;
            if (0.2..=0.3).contains(&ratio) {
                notes.push(format!(
                    "主机实际码率约为客户端请求的 1/4（{:.1} → {:.1} Mbps），属 Apollo 码率折算；如需更清晰请在客户端调高码率。",
                    c as f64 / 1000.0,
                    h as f64 / 1000.0
                ));
            } else {
                notes.push(format!(
                    "主机实际码率低于客户端请求（{:.1} → {:.1} Mbps，比例 {:.0}%）。",
                    c as f64 / 1000.0,
                    h as f64 / 1000.0,
                    ratio * 100.0
                ));
            }
        } else if h == c {
            notes.push("主机按客户端请求码率串流。".into());
        }
    }
    if let Some(c) = client {
        if c < 5000 {
            notes.push("客户端请求码率偏低（< 5 Mbps），画面可能模糊；经阿里云中继外网建议 10–20 Mbps。".into());
        } else if c > 30000 {
            notes.push("请求码率较高（> 30 Mbps），外网经阿里云中继建议控制在 20 Mbps 以内。".into());
        }
    }
    if notes.is_empty() { None } else { Some(notes.join(" ")) }
}

/// 解析已解码的日志行，返回（会话摘要, 去噪后的最近 `max_lines` 行, 过滤掉的噪声行数）。
pub fn parse_lines(lines: &[String], max_lines: usize) -> (SessionSummary, Vec<LogLine>, usize) {
    let mut s = SessionSummary { session_state: "idle".into(), ..Default::default() };
    let mut parsed: Vec<LogLine> = Vec::with_capacity(lines.len());
    let mut noise = 0usize;
    let mut in_probe = false;
    let mut errors_since_session: Vec<String> = Vec::new();
    let mut last_level = String::from("info");

    for raw in lines {
        let raw_trim = raw.trim_end();
        if raw_trim.trim().is_empty() {
            continue;
        }
        let (ts, level, text) = match LINE_RE.captures(raw_trim) {
            Some(c) => (
                Some(c[1].to_string()),
                c[2].to_ascii_lowercase(),
                c.get(3).map(|m| m.as_str().to_string()).unwrap_or_default(),
            ),
            None => (None, "cont".to_string(), raw_trim.to_string()),
        };

        // ---- 会话状态机（基于全部行，不受去噪影响）
        if ts.is_some() {
            last_level = level.clone();
            if text.contains("// Testing for available encoders") {
                in_probe = true;
            } else if text.contains("// Ignore any errors mentioned above") {
                in_probe = false;
            }
            if let Some(c) = VERSION_RE.captures(&text) {
                s.apollo_version = Some(c[1].to_string());
            }
            if let Some(c) = DISPLAY_MODE_RE.captures(&text) {
                s.client_name = Some(c[1].to_string());
                s.requested_resolution = Some(format!("{}x{}", &c[2], &c[3]));
                s.requested_fps = c[4].parse().ok();
            }
            if let Some(c) = CLIENT_BITRATE_RE.captures(&text) {
                s.client_bitrate_kbps = c[1].parse().ok();
            }
            if let Some(c) = HOST_BITRATE_RE.captures(&text) {
                s.host_bitrate_kbps = c[1].parse().ok();
            }
            if text.contains("New streaming session started") {
                s.sessions_started += 1;
                errors_since_session.clear();
                s.encoder = None;
                s.encoder_detail = None;
                s.capture_fps = None;
            }
            if let Some(c) = APP_RE.captures(&text) {
                s.app_name = Some(c[2].to_string());
                match c.get(1).map(|m| m.as_str()) {
                    Some("pausing") => {
                        if !s.connected {
                            s.session_state = "paused".into();
                        }
                    }
                    Some(_) => {}
                    None => {}
                }
            }
            if text.contains("CLIENT CONNECTED") {
                s.connected = true;
                s.connected_since = ts.clone();
                s.session_state = "streaming".into();
            } else if text.contains("CLIENT DISCONNECTED") {
                s.connected = false;
                s.last_disconnect_at = ts.clone();
                s.session_state = "paused".into();
            }
            if !in_probe {
                if let Some(c) = ENCODER_RE.captures(&text) {
                    s.encoder = Some(c[1].to_string());
                }
                if text.starts_with("NvEnc:") {
                    if let Some(c) = NVENC_RE.captures(&text) {
                        s.encoder_detail = Some(c[1].trim().to_string());
                    }
                }
                if let Some(c) = FPS_RE.captures(&text) {
                    s.capture_fps = c[1].parse().ok();
                }
                if let Some(c) = DESKTOP_RE.captures(&text) {
                    s.desktop_resolution = Some(c[1].to_string());
                }
                if (level == "error" || level == "fatal") && !text.contains("// ") {
                    s.total_errors += 1;
                    errors_since_session.push(format!("[{}] {}", ts.clone().unwrap_or_default(), text));
                }
            }
            if let Some(c) = VDISPLAY_RE.captures(&text) {
                s.virtual_display = Some(c[1].trim().to_string());
            } else if text.contains("Virtual Display removed") {
                s.virtual_display = None;
            }
            s.last_event_at = ts.clone();
        }

        // ---- 去噪后的阅读行
        if is_noise(&text) {
            noise += 1;
            continue;
        }
        if ts.is_none() && is_punctuation_only(&text) {
            noise += 1;
            continue;
        }
        let eff_level = if ts.is_some() { level.clone() } else { "cont".to_string() };
        let hl = highlight_of(if ts.is_some() { &level } else { &last_level }, &text)
            .filter(|h| ts.is_some() || h != "error");
        parsed.push(LogLine { ts, level: eff_level, text, highlight: hl });
    }

    s.recent_errors = errors_since_session.len() as u32;
    let n = errors_since_session.len();
    s.recent_error_samples = errors_since_session.into_iter().skip(n.saturating_sub(5)).collect();
    s.bitrate_note = bitrate_note(s.client_bitrate_kbps, s.host_bitrate_kbps);

    let start = parsed.len().saturating_sub(max_lines);
    let tail = parsed.split_off(start);
    (s, tail, noise)
}

/// 只读读取 sunshine.log 并解析（共享读打开，不影响 Apollo 写日志；任何错误都不会 panic）。
pub fn read_report(path: &Path, max_lines: usize) -> ApolloLogReport {
    let mut report = ApolloLogReport { path: path.display().to_string(), ..Default::default() };
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            report.error = Some(format!("无法读取日志文件：{e}"));
            report.summary.session_state = "idle".into();
            return report;
        }
    };
    report.exists = true;
    report.size_bytes = meta.len();
    report.modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);

    let bytes = (|| -> std::io::Result<Vec<u8>> {
        // std 在 Windows 上默认以 FILE_SHARE_READ | WRITE | DELETE 打开，不会锁住 Apollo
        let mut f = File::open(path)?;
        let len = f.metadata()?.len();
        let start = len.saturating_sub(MAX_TAIL_BYTES);
        report.truncated = start > 0;
        let read_start = start.saturating_sub(1);
        f.seek(SeekFrom::Start(read_start))?;
        let mut buf = Vec::with_capacity((len - read_start) as usize);
        f.take(len - read_start).read_to_end(&mut buf)?;
        if report.truncated {
            let skip = buf.iter().position(|b| *b == b'\n').map_or(buf.len(), |i| i + 1);
            buf.drain(..skip);
        }
        Ok(buf)
    })();

    match bytes {
        Ok(b) => {
            let lines = decode_lines(&b);
            report.scanned_lines = lines.len();
            let (summary, tail, noise) = parse_lines(&lines, max_lines);
            report.summary = summary;
            report.lines = tail;
            report.filtered_noise = noise;
        }
        Err(e) => {
            report.error = Some(format!("读取日志失败：{e}"));
            report.summary.session_state = "idle".into();
        }
    }
    report
}

// ------------------------------------------------------------------ 解析结果缓存

/// 缓存键：文件路径 + 长度 + 修改时间 + 行数上限。任一变化（追加、改写、截断、轮转）都会重新解析。
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    path: PathBuf,
    len: u64,
    modified_ms: u64,
    max_lines: usize,
}

/// 线程安全的单条目日志解析缓存（总览页 / 日志页每 5 秒轮询同一文件）。
#[derive(Default)]
pub struct LogCache {
    slot: Mutex<Option<(CacheKey, ApolloLogReport)>>,
}

fn stat_key(path: &Path, max_lines: usize) -> Option<CacheKey> {
    let meta = std::fs::metadata(path).ok()?;
    let modified_ms = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(CacheKey { path: path.to_path_buf(), len: meta.len(), modified_ms, max_lines })
}

impl LogCache {
    /// 读取报告；返回 `(报告, 是否命中缓存)`。文件不存在 / 读取出错 / 无法取得修改时间时不缓存。
    pub fn read(&self, path: &Path, max_lines: usize) -> (ApolloLogReport, bool) {
        let Some(key) = stat_key(path, max_lines) else {
            if let Ok(mut slot) = self.slot.lock() {
                *slot = None;
            }
            return (read_report(path, max_lines), false);
        };
        if let Ok(slot) = self.slot.lock() {
            if let Some((k, report)) = slot.as_ref() {
                if *k == key {
                    return (report.clone(), true);
                }
            }
        }
        let report = read_report(path, max_lines);
        // 以报告自身采集到的长度 / 修改时间作为键：解析期间文件若继续增长，下次轮询必然失效重读
        let cacheable = report.exists && report.error.is_none();
        if let Ok(mut slot) = self.slot.lock() {
            *slot = match (cacheable, report.modified_ms) {
                (true, Some(modified_ms)) => Some((
                    CacheKey { path: key.path, len: report.size_bytes, modified_ms, max_lines },
                    report.clone(),
                )),
                _ => None,
            };
        }
        (report, false)
    }
}

static GLOBAL_CACHE: LazyLock<LogCache> = LazyLock::new(LogCache::default);

/// 带缓存的 `read_report`：文件长度与修改时间未变时直接返回上次解析结果。
pub fn read_report_cached(path: &Path, max_lines: usize) -> ApolloLogReport {
    GLOBAL_CACHE.read(path, max_lines).0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bytes() -> Vec<u8> {
        let mut b: Vec<u8> = Vec::new();
        let push = |b: &mut Vec<u8>, s: &str| {
            b.extend_from_slice(s.as_bytes());
            b.extend_from_slice(b"\r\n");
        };
        push(&mut b, "[2026-11-25 15:18:07.999]: Info: Apollo version: 0.4.6 commit: 0cd32abaaa141d");
        push(&mut b, "[2026-11-25 15:18:08.374]: Info: // Testing for available encoders, this may generate errors. You can safely ignore those errors. //");
        push(&mut b, "[2026-11-25 15:18:08.712]: Info: Creating encoder [h264_nvenc]");
        push(&mut b, "[2026-11-25 15:18:09.456]: Error: NvEnc: gpu doesn't support YUV444 encode");
        push(&mut b, "[2026-11-25 15:18:09.547]: Info: // Ignore any errors mentioned above, they are not relevant. //");
        push(&mut b, "[2026-11-25 15:25:09.378]: Info: Display mode for client [phone] requested to [1920x1080x120]");
        push(&mut b, "[2026-11-25 15:25:10.349]: Info: Client Requested bitrate is [20000kbps]");
        push(&mut b, "[2026-11-25 15:25:10.349]: Info: Host Streaming bitrate is [5000kbps]");
        push(&mut b, "[2026-11-25 15:25:10.349]: Info: New streaming session started [active sessions: 1]");
        push(&mut b, "[2026-11-25 15:25:10.503]: Info: Session resuming for app [Virtual Desktop].");
        push(&mut b, "[2026-11-25 15:25:10.764]: Info: CLIENT CONNECTED");
        push(&mut b, "[2026-11-25 15:25:10.800]: Info: Color coding: SDR (Rec. 601)");
        push(&mut b, "[2026-11-25 15:25:10.801]: Info: Color range: JPEG");
        push(&mut b, "[2026-11-25 15:25:10.802]: Info: Client dynamicRange: 0, Display is HDR: false");
        push(&mut b, "Red Primary        : [0.679999,0.32]");
        push(&mut b, "Max Luminance      : 240 nits");
        push(&mut b, "[2026-11-25 15:25:11.139]: Info: Desktop resolution [3840x2160]");
        push(&mut b, "[2026-11-25 15:25:11.139]: Info: Requested frame rate [120fps]");
        push(&mut b, "[2026-11-25 15:25:11.139]: Info: Creating encoder [hevc_nvenc]");
        push(&mut b, "[2026-11-25 15:25:11.179]: Info: NvEnc: created encoder HEVC P1 async two-pass rfi");
        // GBK 中文错误行："远程主机强迫关闭了一个现有的连接。"
        let (gbk, _, _) = encoding_rs::GBK.encode("远程主机强迫关闭了一个现有的连接。");
        b.extend_from_slice(b"[2026-11-25 15:26:04.589]: Error: Couldn't receive data from udp socket: ");
        b.extend_from_slice(&gbk);
        b.extend_from_slice(b"\r\n");
        b
    }

    #[test]
    fn parses_session_with_gbk_line() {
        let lines = decode_lines(&sample_bytes());
        let (s, tail, noise) = parse_lines(&lines, DEFAULT_MAX_LINES);
        assert_eq!(s.apollo_version.as_deref(), Some("0.4.6"));
        assert_eq!(s.client_name.as_deref(), Some("phone"));
        assert_eq!(s.requested_resolution.as_deref(), Some("1920x1080"));
        assert_eq!(s.requested_fps, Some(120));
        assert_eq!(s.capture_fps, Some(120));
        assert_eq!(s.client_bitrate_kbps, Some(20000));
        assert_eq!(s.host_bitrate_kbps, Some(5000));
        assert!(s.bitrate_note.as_deref().unwrap().contains("1/4"));
        assert_eq!(s.app_name.as_deref(), Some("Virtual Desktop"));
        assert_eq!(s.encoder.as_deref(), Some("hevc_nvenc"));
        assert_eq!(s.encoder_detail.as_deref(), Some("HEVC P1 async two-pass rfi"));
        assert_eq!(s.desktop_resolution.as_deref(), Some("3840x2160"));
        assert!(s.connected);
        assert_eq!(s.session_state, "streaming");
        // 编码器探测期间的错误不计入；GBK 中文错误计入
        assert_eq!(s.recent_errors, 1);
        assert_eq!(s.total_errors, 1);
        assert!(s.recent_error_samples[0].contains("远程主机强迫关闭了一个现有的连接"));
        // 5 条色彩刷屏行被过滤
        assert_eq!(noise, 5);
        assert!(tail.iter().all(|l| !is_noise(&l.text)));
        let gbk_line = tail.last().unwrap();
        assert_eq!(gbk_line.level, "error");
        assert_eq!(gbk_line.highlight.as_deref(), Some("error"));
        assert!(tail.iter().any(|l| l.highlight.as_deref() == Some("connect")));
        assert!(tail.iter().any(|l| l.highlight.as_deref() == Some("bitrate")));
    }

    #[test]
    fn disconnect_resets_connected() {
        let mut bytes = sample_bytes();
        bytes.extend_from_slice(b"[2026-11-25 15:35:16.866]: Info: CLIENT DISCONNECTED\r\n");
        bytes.extend_from_slice(b"[2026-11-25 15:35:17.033]: Info: Session pausing for app [Desktop].\r\n");
        let (s, _, _) = parse_lines(&decode_lines(&bytes), 150);
        assert!(!s.connected);
        assert_eq!(s.session_state, "paused");
        assert_eq!(s.last_disconnect_at.as_deref(), Some("2026-11-25 15:35:16.866"));
        assert_eq!(s.app_name.as_deref(), Some("Desktop"));
    }

    #[test]
    fn new_session_resets_error_count_and_equal_bitrate_note() {
        let mut bytes = sample_bytes();
        bytes.extend_from_slice(b"[2026-11-25 16:00:00.000]: Info: Client Requested bitrate is [15000kbps]\r\n");
        bytes.extend_from_slice(b"[2026-11-25 16:00:00.000]: Info: Host Streaming bitrate is [15000kbps]\r\n");
        bytes.extend_from_slice(b"[2026-11-25 16:00:00.001]: Info: New streaming session started [active sessions: 1]\r\n");
        let (s, _, _) = parse_lines(&decode_lines(&bytes), 150);
        assert_eq!(s.sessions_started, 2);
        assert_eq!(s.recent_errors, 0);
        assert_eq!(s.total_errors, 1);
        assert!(s.bitrate_note.as_deref().unwrap().contains("按客户端请求码率"));
        assert!(s.encoder.is_none(), "新会话尚未创建编码器");
    }

    #[test]
    fn low_bitrate_note() {
        assert!(bitrate_note(Some(2500), Some(2500)).unwrap().contains("偏低"));
        assert!(bitrate_note(None, None).is_none());
    }

    #[test]
    fn max_lines_limit_and_garbage_never_panics() {
        let mut bytes = Vec::new();
        for i in 0..400 {
            bytes.extend_from_slice(format!("[2026-11-25 10:00:00.{i:03}]: Info: line {i}\r\n").as_bytes());
        }
        bytes.extend_from_slice(&[0xFF, 0xFE, 0x80, 0x81, b'\n', 0xC3, b'\r', b'\n']);
        let (_, tail, _) = parse_lines(&decode_lines(&bytes), 150);
        assert_eq!(tail.len(), 150);
    }

    #[test]
    fn missing_file_reports_error() {
        let r = read_report(Path::new(r"Z:\definitely\not\here\sunshine.log"), 150);
        assert!(!r.exists);
        assert!(r.error.is_some());
    }

    #[test]
    fn reads_real_file_from_disk() {
        let dir = std::env::temp_dir().join(format!("rsc-apollo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sunshine.log");
        std::fs::write(&p, sample_bytes()).unwrap();
        let r = read_report(&p, 150);
        assert!(r.exists && r.error.is_none());
        assert!(r.summary.connected);
        assert!(!r.lines.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn set_mtime(p: &Path, secs_after_epoch: u64) {
        let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs_after_epoch)).unwrap();
    }

    #[test]
    fn cache_hits_when_unchanged_and_invalidates_on_change() {
        let dir = std::env::temp_dir().join(format!("rsc-apollo-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sunshine.log");
        std::fs::write(&p, sample_bytes()).unwrap();
        set_mtime(&p, 1_800_000_000);
        let cache = LogCache::default();

        let (r1, hit1) = cache.read(&p, 150);
        assert!(!hit1, "首次读取必须解析");
        assert!(r1.summary.connected);
        let (r2, hit2) = cache.read(&p, 150);
        assert!(hit2, "文件未变化应命中缓存");
        assert_eq!(r2.lines, r1.lines);
        // 行数上限不同不得复用
        assert!(!cache.read(&p, 10).1);
        assert!(cache.read(&p, 10).1);

        // 追加：长度变化 → 失效重读
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, b"[2026-11-25 15:35:16.866]: Info: CLIENT DISCONNECTED\r\n").unwrap();
        drop(f);
        set_mtime(&p, 1_800_000_000);
        let (r3, hit3) = cache.read(&p, 150);
        assert!(!hit3, "追加后必须重新解析");
        assert!(!r3.summary.connected);
        assert!(cache.read(&p, 150).1);

        // 同长度改写，仅修改时间变化 → 失效重读
        let mut bytes = std::fs::read(&p).unwrap();
        let pos = bytes.windows(12).rposition(|w| w == b"DISCONNECTED").unwrap();
        bytes[pos..pos + 12].copy_from_slice(b"XISCONNECTED");
        std::fs::write(&p, &bytes).unwrap();
        set_mtime(&p, 1_800_000_060);
        let (r4, hit4) = cache.read(&p, 150);
        assert!(!hit4, "修改时间变化必须重新解析");
        assert!(r4.summary.connected, "改写后的断开行不再被识别");

        // 截断 / 轮转：长度变小 → 失效重读
        std::fs::write(&p, b"[2026-11-26 09:00:00.000]: Info: Apollo version: 0.4.7\r\n").unwrap();
        set_mtime(&p, 1_800_000_060);
        let (r5, hit5) = cache.read(&p, 150);
        assert!(!hit5);
        assert_eq!(r5.summary.apollo_version.as_deref(), Some("0.4.7"));

        // 文件被删除：不命中旧缓存
        std::fs::remove_file(&p).unwrap();
        let (r6, hit6) = cache.read(&p, 150);
        assert!(!hit6 && !r6.exists);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
