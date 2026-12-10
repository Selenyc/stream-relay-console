//! 中继主机（配置中的 `aliyunHost`）白名单 SSH 采集与控制。
//!
//! 安全边界：
//! - 只允许 6 个硬编码枚举操作，前端只能传入枚举名，绝不透传任意命令字符串；
//! - 远端脚本为编译期常量，仅替换已校验的主机与端口占位符，并以 base64 传输，避免占位符里的引号破坏命令行；
//! - SSH 私钥只以路径形式交给 ssh.exe `-i`，本程序从不读取、打印或返回其内容；
//! - ssh.exe 只取 `%SystemRoot%\System32\OpenSSH\ssh.exe`，不回退 PATH 搜索；
//! - 默认 `StrictHostKeyChecking=yes`：主机密钥必须已在 known_hosts 中，未知主机一律拒绝；
//! - ssh.exe 以 `CREATE_NO_WINDOW` 启动，`ConnectTimeout=6`，单次执行硬超时 15 秒；
//! - 脚本只涉及 systemd / tailscale / sysctl，不触碰 Web 服务、数据库、防火墙与 DNS（单元测试会扫描脚本确保这一点）；
//! - `/healthz` 探测跳过证书校验，只作可达性参考，不构成身份或证书有效性的证明。

use crate::config_store::{is_safe_path, is_valid_host, is_valid_user, ConsoleConfig};
use crate::proc_util::{self, now_ms, CmdOutput};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const SSH_EXEC_TIMEOUT: Duration = Duration::from_secs(15);
pub const TUNED_BUFFER: u64 = 7_500_000;
/// 内核默认 UDP 缓冲（仅用于展示与判定，不再作为回滚时的硬写值）。
pub const DEFAULT_BUFFER: u64 = 212_992;

/// 6 个白名单操作。serde 反序列化只接受精确的枚举名，其余一律拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AliyunOp {
    Inspect,
    StartRelay,
    StopRelay,
    RestartRelay,
    ApplyUdpTuning,
    RevertUdpTuning,
}

impl AliyunOp {
    pub const ALL: [AliyunOp; 6] = [
        AliyunOp::Inspect,
        AliyunOp::StartRelay,
        AliyunOp::StopRelay,
        AliyunOp::RestartRelay,
        AliyunOp::ApplyUdpTuning,
        AliyunOp::RevertUdpTuning,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Inspect => "Inspect",
            Self::StartRelay => "StartRelay",
            Self::StopRelay => "StopRelay",
            Self::RestartRelay => "RestartRelay",
            Self::ApplyUdpTuning => "ApplyUdpTuning",
            Self::RevertUdpTuning => "RevertUdpTuning",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Inspect => "状态采集",
            Self::StartRelay => "启动中继",
            Self::StopRelay => "停止中继",
            Self::RestartRelay => "重启中继",
            Self::ApplyUdpTuning => "应用 UDP 缓冲优化（7.5 MB）",
            Self::RevertUdpTuning => "按原值基线恢复 UDP 缓冲",
        }
    }

    pub fn is_mutating(self) -> bool {
        !matches!(self, Self::Inspect)
    }

    fn template(self) -> &'static str {
        match self {
            Self::Inspect => SCRIPT_INSPECT,
            Self::StartRelay => SCRIPT_START_RELAY,
            Self::StopRelay => SCRIPT_STOP_RELAY,
            Self::RestartRelay => SCRIPT_RESTART_RELAY,
            Self::ApplyUdpTuning => SCRIPT_APPLY_UDP,
            Self::RevertUdpTuning => SCRIPT_REVERT_UDP,
        }
    }

    /// 生成远端 bash 脚本（仅替换已校验的 `{HOST}` / `{PORT}`）。
    pub fn script(self, host: &str, port: u16) -> Result<String, String> {
        if !is_valid_host(host) {
            return Err("中继主机地址非法".into());
        }
        if port == 0 {
            return Err("中继端口非法".into());
        }
        Ok(self.template().replace("{HOST}", host).replace("{PORT}", &port.to_string()))
    }
}

// ------------------------------------------------------------------ 远端脚本（编译期常量）

const SCRIPT_COMMON_TAIL: &str = r#"
echo "svc_active=$(systemctl is-active tailscaled 2>/dev/null)"
for k in rmem_max wmem_max rmem_default wmem_default; do echo "sysctl_$k=$(cat /proc/sys/net/core/$k 2>/dev/null)"; done
P=$(sudo -n tailscale debug prefs 2>/dev/null)
echo "relay_port=$(printf '%s' "$P" | grep -o '"RelayServerPort": *[0-9-]*' | grep -o '[0-9-]*$' | head -1)"
"#;

const SCRIPT_INSPECT: &str = r#"
IF=$(ip -o -4 route show default 2>/dev/null | awk '{print $5; exit}'); [ -n "$IF" ] || IF=eth0
echo "net_if=$IF"
echo "svc_active=$(systemctl is-active tailscaled 2>/dev/null)"
echo "svc_enabled=$(systemctl is-enabled tailscaled 2>/dev/null)"
U=$(sudo -n ss -Hulnp "sport = :{PORT}" 2>/dev/null); [ -n "$U" ] || U=$(ss -Huln "sport = :{PORT}" 2>/dev/null)
echo "udp_listen_count=$(printf '%s\n' "$U" | grep -c ':{PORT}')"
echo "udp_listen_proc=$(printf '%s' "$U" | grep -o 'tailscaled' | head -1)"
PID=$(pidof tailscaled 2>/dev/null | awk '{print $1}')
echo "ts_pid=$PID"
echo "clk_tck=$(getconf CLK_TCK 2>/dev/null || echo 100)"
nd() { awk -v IF="$IF" '{ sub(/^ +/, ""); if (index($0, IF ":") == 1) { sub(/^[^:]*:/, ""); print $1, $9 } }' /proc/net/dev; }
pc() { if [ -n "$PID" ] && [ -r "/proc/$PID/stat" ]; then awk '{print $14+$15}' "/proc/$PID/stat"; else echo 0; fi; }
T1=$(date +%s%N); NA=$(nd); C1=$(pc)
sleep 2
T2=$(date +%s%N); NB=$(nd); C2=$(pc)
echo "net1=$T1 $NA"
echo "net2=$T2 $NB"
echo "cpu_ticks=$C1 $C2"
[ -n "$PID" ] && echo "ts_rss_kb=$(awk '/^VmRSS:/{print $2}' /proc/$PID/status 2>/dev/null)"
echo "loadavg=$(cut -d' ' -f1-3 /proc/loadavg)"
echo "ncpu=$(nproc 2>/dev/null)"
awk '/^MemTotal:/{print "mem_total_kb="$2} /^MemAvailable:/{print "mem_avail_kb="$2}' /proc/meminfo
awk '/^Udp:/{ if (h == "") { h = $0 } else { print "udp_hdr=" h; print "udp_val=" $0 } }' /proc/net/snmp
for k in rmem_max wmem_max rmem_default wmem_default; do echo "sysctl_$k=$(cat /proc/sys/net/core/$k 2>/dev/null)"; done
if [ -f /etc/sysctl.d/99-tailscale-relay-udp.conf ]; then echo tuning_file=1; else echo tuning_file=0; fi
echo "ts_version=$(tailscale version 2>/dev/null | head -1)"
P=$(sudo -n tailscale debug prefs 2>/dev/null)
echo "relay_port=$(printf '%s' "$P" | grep -o '"RelayServerPort": *[0-9-]*' | grep -o '[0-9-]*$' | head -1)"
echo "relay_endpoints=$(printf '%s' "$P" | tr -d '\n\t ' | grep -o '"RelayServerStaticEndpoints":\[[^]]*\]' | sed 's/.*:\[//; s/\]$//; s/"//g')"
echo "uptime_s=$(cut -d' ' -f1 /proc/uptime)"
echo "__RC=0"
"#;

const SCRIPT_START_RELAY: &str = r#"
sudo -n systemctl start tailscaled || { echo "err=systemctl start tailscaled 失败"; exit 11; }
ok=0
for i in 1 2 3 4 5 6 7 8; do
  if sudo -n tailscale set --relay-server-port={PORT} --relay-server-static-endpoints="{HOST}:{PORT}" 2>/tmp/.rsc_set_err; then ok=1; break; fi
  sleep 1
done
[ "$ok" = 1 ] || { echo "err=tailscale set 失败：$(head -c 300 /tmp/.rsc_set_err)"; rm -f /tmp/.rsc_set_err; exit 12; }
rm -f /tmp/.rsc_set_err
echo "msg=tailscaled 已启动，Peer Relay 监听 UDP {PORT}，静态端点 {HOST}:{PORT}"
__COMMON__
echo "__RC=0"
"#;

const SCRIPT_STOP_RELAY: &str = r#"
if [ "$(systemctl is-active tailscaled 2>/dev/null)" != "active" ]; then
  echo "msg=tailscaled 本就未运行，无需停止"
else
  sudo -n tailscale set --relay-server-port="" --relay-server-static-endpoints="" && sudo -n systemctl stop tailscaled || { echo "err=停止中继失败"; exit 21; }
  echo "msg=已清除 Peer Relay 配置并停止 tailscaled（未修改开机自启设置）"
fi
__COMMON__
echo "__RC=0"
"#;

const SCRIPT_RESTART_RELAY: &str = r#"
sudo -n systemctl restart tailscaled || { echo "err=systemctl restart tailscaled 失败"; exit 31; }
ok=0
for i in 1 2 3 4 5 6 7 8; do
  if sudo -n tailscale set --relay-server-port={PORT} --relay-server-static-endpoints="{HOST}:{PORT}" 2>/tmp/.rsc_set_err; then ok=1; break; fi
  sleep 1
done
[ "$ok" = 1 ] || { echo "err=tailscale set 失败：$(head -c 300 /tmp/.rsc_set_err)"; rm -f /tmp/.rsc_set_err; exit 32; }
rm -f /tmp/.rsc_set_err
echo "msg=tailscaled 已重启，Peer Relay 配置已重新确认（UDP {PORT} / {HOST}:{PORT}）"
__COMMON__
echo "__RC=0"
"#;

/// 首次应用前保存的 sysctl 原值基线（不在 /etc/sysctl.d 下，开机不会被加载）。
pub const BASELINE_FILE: &str = "/var/lib/remote-stream-console/udp-sysctl-baseline.conf";

/// 写入调优文件的首行归属标记：首行不是它，就一律视为他人配置，既不覆盖也不删除。
pub const TUNING_FILE_MARKER: &str =
    "# Tailscale Peer Relay UDP buffer tuning (managed by remote-stream-console)";

const SCRIPT_APPLY_UDP: &str = r#"
B=/var/lib/remote-stream-console/udp-sysctl-baseline.conf
F=/etc/sysctl.d/99-tailscale-relay-udp.conf
MARK='# Tailscale Peer Relay UDP buffer tuning (managed by remote-stream-console)'
if sudo -n test -f "$F"; then
  HEAD=$(sudo -n head -n 1 "$F" 2>/dev/null | tr -d '\r')
  case "$HEAD" in
    "$MARK"*) ;;
    *) echo "err=$F 已存在且首行不是本工具归属标记，拒绝覆盖他人配置"; exit 46;;
  esac
fi
if sudo -n test -f "$B"; then
  echo "baseline=kept"
elif [ -f "$F" ]; then
  echo "baseline=skipped"
else
  BL=""
  for k in rmem_max wmem_max rmem_default wmem_default; do
    v=$(cat /proc/sys/net/core/$k 2>/dev/null)
    case "$v" in ''|*[!0-9]*) echo "err=读取 net.core.$k 原值失败，未应用调优"; exit 43;; esac
    BL="${BL}$k=$v
"
  done
  sudo -n install -d -m 0755 /var/lib/remote-stream-console || { echo "err=创建基线目录失败，未应用调优"; exit 44; }
  printf '%s' "$BL" | sudo -n tee "$B" >/dev/null || { echo "err=保存原值基线失败，未应用调优"; exit 45; }
  SAVED=$(sudo -n cat "$B" 2>/dev/null)
  for k in rmem_max wmem_max rmem_default wmem_default; do
    v=$(printf '%s\n' "$SAVED" | awk -F= -v k="$k" '$1 == k { print $2; exit }')
    case "$v" in ''|*[!0-9]*) echo "err=基线回读校验失败，未应用调优"; exit 45;; esac
  done
  echo "baseline=saved"
fi
sudo -n tee "$F" >/dev/null <<'RSC_EOF'
# Tailscale Peer Relay UDP buffer tuning (managed by remote-stream-console)
net.core.rmem_max = 7500000
net.core.wmem_max = 7500000
net.core.rmem_default = 1048576
net.core.wmem_default = 1048576
RSC_EOF
[ $? -eq 0 ] || { echo "err=写入 /etc/sysctl.d/99-tailscale-relay-udp.conf 失败"; exit 41; }
sudo -n sysctl -p "$F" >/dev/null || { echo "err=sysctl -p 失败"; exit 42; }
echo "msg=UDP 缓冲已调至 rmem_max/wmem_max = 7500000（原值基线：$(sudo -n test -f "$B" && echo 已保存 || echo 未保存)）"
__COMMON__
echo "__RC=0"
"#;

const SCRIPT_REVERT_UDP: &str = r#"
B=/var/lib/remote-stream-console/udp-sysctl-baseline.conf
F=/etc/sysctl.d/99-tailscale-relay-udp.conf
MARK='# Tailscale Peer Relay UDP buffer tuning (managed by remote-stream-console)'
if ! sudo -n test -f "$B"; then
  echo "err=未找到原值基线 $B：拒绝删除 $F 或写回默认缓冲，请人工确认后再处理"
  exit 53
fi
BL=$(sudo -n cat "$B" 2>/dev/null)
bl() { printf '%s\n' "$BL" | awk -F= -v k="$1" '$1 == k { print $2; exit }'; }
ok=1
for k in rmem_max wmem_max rmem_default wmem_default; do
  case "$(bl $k)" in ''|*[!0-9]*) ok=0;; esac
done
if [ "$ok" != 1 ]; then
  echo "err=原值基线内容无效：拒绝删除 $F 或写回默认缓冲，请人工确认后再处理"
  exit 54
fi
if sudo -n test -f "$F"; then
  HEAD=$(sudo -n head -n 1 "$F" 2>/dev/null | tr -d '\r')
  case "$HEAD" in
    "$MARK"*) ;;
    *) echo "err=$F 首行不是本工具归属标记，拒绝删除他人配置"; exit 55;;
  esac
fi
R=$(bl rmem_max); W=$(bl wmem_max); RD=$(bl rmem_default); WD=$(bl wmem_default); SRC=baseline
sudo -n rm -f "$F" || { echo "err=删除调优文件失败"; exit 51; }
sudo -n sysctl -w net.core.rmem_max=$R net.core.wmem_max=$W net.core.rmem_default=$RD net.core.wmem_default=$WD >/dev/null || { echo "err=sysctl -w 失败"; exit 52; }
sudo -n rm -f "$B"
echo "restore_source=$SRC"
echo "msg=已删除调优文件并按原值基线恢复（rmem_max=$R wmem_max=$W rmem_default=$RD wmem_default=$WD）"
__COMMON__
echo "__RC=0"
"#;

/// 展开公共尾部。
fn expand(script: String) -> String {
    script.replace("__COMMON__", SCRIPT_COMMON_TAIL)
}

// ------------------------------------------------------------------ base64（无外部依赖）

pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// 远端执行入口：脚本以 base64 传输，远端解码后作为 `bash -c` 参数执行（stdin 为空，不会被吞脚本）。
pub fn remote_command(script: &str) -> String {
    format!("bash -c \"$(echo {} | base64 -d)\"", base64_encode(script.as_bytes()))
}

/// 未找到 Windows OpenSSH 客户端时的统一提示。
pub const SSH_CLIENT_HINT: &str = "未找到 Windows OpenSSH 客户端：System32\\OpenSSH\\ssh.exe。\
请先在「设置 → 应用 → 可选功能」中安装 OpenSSH 客户端；本程序不会从 PATH 搜索 ssh.exe。";

/// 系统目录（`GetSystemDirectoryW`），不信任可被用户改写的 `SystemRoot` 环境变量。
#[cfg(windows)]
fn system_dir() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buf = [0u16; 260];
    // SAFETY: GetSystemDirectoryW 最多写入 buf.len() 个 UTF-16 码元。
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..len])))
}

#[cfg(not(windows))]
fn system_dir() -> Option<PathBuf> {
    None
}

/// 只接受 `%SystemRoot%\System32\OpenSSH\ssh.exe`，绝不回退到 PATH 搜索。
fn ssh_exe() -> Result<String, String> {
    let dir = system_dir().ok_or_else(|| SSH_CLIENT_HINT.to_string())?;
    let path = dir.join(r"OpenSSH\ssh.exe");
    if path.is_file() {
        Ok(path.display().to_string())
    } else {
        Err(SSH_CLIENT_HINT.into())
    }
}

/// 构造 ssh.exe 参数（私钥只以路径传递）。
pub fn ssh_args(cfg: &ConsoleConfig, remote: &str) -> Result<Vec<String>, String> {
    if !is_valid_host(&cfg.aliyun_host) || !is_valid_user(&cfg.aliyun_user) {
        return Err("中继主机或用户名配置非法".into());
    }
    if cfg.ssh_key_path.trim().is_empty() {
        return Err(SSH_KEY_HINT.into());
    }
    if !is_safe_path(&cfg.ssh_key_path) {
        return Err("SSH 密钥路径非法".into());
    }
    Ok(vec![
        "-i".into(),
        cfg.ssh_key_path.clone(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=6".into(),
        "-o".into(),
        // 未知主机一律拒绝：必须先由管理员手动核对并把主机密钥写入 known_hosts
        "StrictHostKeyChecking=yes".into(),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "ServerAliveInterval=5".into(),
        "-o".into(),
        "ServerAliveCountMax=2".into(),
        "-o".into(),
        "LogLevel=ERROR".into(),
        "-n".into(),
        "-T".into(),
        format!("{}@{}", cfg.aliyun_user, cfg.aliyun_host),
        remote.to_string(),
    ])
}

/// 未配置 SSH 私钥路径时的统一提示。
pub const SSH_KEY_HINT: &str =
    "尚未配置 SSH 私钥：请在 config.json 中填写 sshKeyPath（只传路径，本程序不会读取私钥内容）";

fn run_ssh(cfg: &ConsoleConfig, op: AliyunOp) -> Result<CmdOutput, String> {
    if cfg.ssh_key_path.trim().is_empty() {
        return Err(SSH_KEY_HINT.into());
    }
    if !Path::new(&cfg.ssh_key_path).is_file() {
        return Err("找不到 SSH 密钥文件（只检查存在性，不读取内容），请检查 config.json 中的 sshKeyPath".into());
    }
    let script = expand(op.script(&cfg.aliyun_host, cfg.relay_port)?);
    let args = ssh_args(cfg, &remote_command(&script))?;
    let exe = ssh_exe()?;
    let mut cmd = proc_util::new_command(&exe);
    cmd.args(&args);
    proc_util::run_with_timeout(cmd, SSH_EXEC_TIMEOUT)
}

// ------------------------------------------------------------------ 结果结构与解析

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UdpStats {
    pub in_datagrams: Option<u64>,
    pub out_datagrams: Option<u64>,
    pub no_ports: Option<u64>,
    pub in_errors: Option<u64>,
    pub rcvbuf_errors: Option<u64>,
    pub sndbuf_errors: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HealthCheck {
    pub ok: bool,
    pub status: Option<u16>,
    pub ms: u64,
    pub body: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AliyunInspect {
    pub ok: bool,
    pub error: Option<String>,
    pub ssh_ms: u64,
    pub host: String,
    pub relay_port: u16,
    pub svc_active: String,
    pub svc_enabled: String,
    pub udp_listening: bool,
    pub udp_listen_proc: String,
    pub relay_port_configured: Option<i64>,
    pub relay_endpoints: String,
    pub relay_configured: bool,
    pub net_if: String,
    pub rx_mbps: Option<f64>,
    pub tx_mbps: Option<f64>,
    pub ts_cpu_pct: Option<f64>,
    pub ts_rss_mb: Option<f64>,
    pub loadavg: String,
    pub ncpu: Option<u32>,
    pub mem_total_mib: Option<u64>,
    pub mem_avail_mib: Option<u64>,
    pub udp: UdpStats,
    pub rmem_max: Option<u64>,
    pub wmem_max: Option<u64>,
    pub rmem_default: Option<u64>,
    pub wmem_default: Option<u64>,
    pub tuning_file: bool,
    pub tuning_applied: bool,
    pub ts_version: String,
    pub uptime_s: Option<f64>,
    pub health: HealthCheck,
    pub tailnet_online: Option<bool>,
    pub tailnet_path: String,
    pub checked_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AliyunActionResult {
    pub ok: bool,
    pub op: String,
    pub label: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub elapsed_ms: u64,
    pub message: String,
    pub output: Vec<String>,
    pub rmem_max: Option<u64>,
    pub wmem_max: Option<u64>,
    pub svc_active: String,
    pub relay_port_configured: Option<i64>,
}

fn kv_map(output: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in output.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                map.insert(k.to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn num<T: std::str::FromStr>(m: &HashMap<String, String>, k: &str) -> Option<T> {
    m.get(k).and_then(|v| v.trim().parse::<T>().ok())
}

fn parse_net(line: &str) -> Option<(u128, u64, u64)> {
    let mut it = line.split_whitespace();
    let t = it.next()?.parse::<u128>().ok()?;
    let rx = it.next()?.parse::<u64>().ok()?;
    let tx = it.next()?.parse::<u64>().ok()?;
    Some((t, rx, tx))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 解析 Inspect 脚本输出（纯函数，便于单测）。
pub fn parse_inspect(output: &str) -> AliyunInspect {
    let m = kv_map(output);
    let mut r = AliyunInspect {
        ok: m.get("__RC").map(|v| v == "0").unwrap_or(false),
        net_if: m.get("net_if").cloned().unwrap_or_default(),
        svc_active: m.get("svc_active").cloned().unwrap_or_default(),
        svc_enabled: m.get("svc_enabled").cloned().unwrap_or_default(),
        udp_listening: num::<u32>(&m, "udp_listen_count").unwrap_or(0) > 0,
        udp_listen_proc: m.get("udp_listen_proc").cloned().unwrap_or_default(),
        loadavg: m.get("loadavg").cloned().unwrap_or_default(),
        ncpu: num(&m, "ncpu"),
        rmem_max: num(&m, "sysctl_rmem_max"),
        wmem_max: num(&m, "sysctl_wmem_max"),
        rmem_default: num(&m, "sysctl_rmem_default"),
        wmem_default: num(&m, "sysctl_wmem_default"),
        tuning_file: m.get("tuning_file").map(|v| v == "1").unwrap_or(false),
        ts_version: m.get("ts_version").cloned().unwrap_or_default(),
        relay_port_configured: num(&m, "relay_port"),
        relay_endpoints: m.get("relay_endpoints").cloned().unwrap_or_default(),
        uptime_s: num(&m, "uptime_s"),
        ..Default::default()
    };
    r.tuning_applied = r.rmem_max.unwrap_or(0) >= TUNED_BUFFER && r.wmem_max.unwrap_or(0) >= TUNED_BUFFER;
    r.mem_total_mib = num::<u64>(&m, "mem_total_kb").map(|k| k / 1024);
    r.mem_avail_mib = num::<u64>(&m, "mem_avail_kb").map(|k| k / 1024);
    r.ts_rss_mb = num::<f64>(&m, "ts_rss_kb").map(|k| round2(k / 1024.0));

    if let (Some(a), Some(b)) = (
        m.get("net1").and_then(|l| parse_net(l)),
        m.get("net2").and_then(|l| parse_net(l)),
    ) {
        let dt = (b.0.saturating_sub(a.0)) as f64 / 1e9;
        if dt > 0.1 {
            r.rx_mbps = Some(round2(b.1.saturating_sub(a.1) as f64 * 8.0 / dt / 1e6));
            r.tx_mbps = Some(round2(b.2.saturating_sub(a.2) as f64 * 8.0 / dt / 1e6));
            if let (Some(ticks), Some(clk)) = (m.get("cpu_ticks"), num::<f64>(&m, "clk_tck")) {
                let v: Vec<f64> = ticks.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                if v.len() == 2 && clk > 0.0 && v[1] >= v[0] {
                    r.ts_cpu_pct = Some(round2((v[1] - v[0]) / clk / dt * 100.0));
                }
            }
        }
    }

    if let (Some(h), Some(v)) = (m.get("udp_hdr"), m.get("udp_val")) {
        let names: Vec<&str> = h.split_whitespace().skip(1).collect();
        let vals: Vec<u64> = v.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        let get = |n: &str| names.iter().position(|x| *x == n).and_then(|i| vals.get(i).copied());
        r.udp = UdpStats {
            in_datagrams: get("InDatagrams"),
            out_datagrams: get("OutDatagrams"),
            no_ports: get("NoPorts"),
            in_errors: get("InErrors"),
            rcvbuf_errors: get("RcvbufErrors"),
            sndbuf_errors: get("SndbufErrors"),
        };
    }
    r.relay_configured = r.relay_port_configured.map(|p| p > 0).unwrap_or(false);
    r
}

/// 过滤并截断远端输出，屏蔽疑似敏感行。
pub fn tidy_output(text: &str) -> Vec<String> {
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty())
        .map(|l| crate::diagnostics::sanitize_text(l))
        .collect();
    let n = lines.len();
    lines.into_iter().skip(n.saturating_sub(40)).collect()
}

fn ssh_error_text(out: &CmdOutput) -> String {
    if out.timed_out {
        return "SSH 执行超时（15 秒）".into();
    }
    let t = out.combined();
    let lower = t.to_ascii_lowercase();
    let hint = if lower.contains("timed out") || lower.contains("connection timed out") {
        "连接超时：请检查阿里云是否在线、22 端口是否可达"
    } else if lower.contains("permission denied") {
        "认证失败：SSH 密钥未被服务器接受"
    } else if lower.contains("host key verification failed") || lower.contains("remote host identification has changed") {
        "主机密钥校验失败：本程序要求 StrictHostKeyChecking=yes，请先手动执行 ssh 核对指纹并写入 known_hosts"
    } else if lower.contains("no matching host key") || lower.contains("host key for") {
        "主机密钥未记录：请先手动执行 ssh 连接一次，核对并接受主机指纹后重试"
    } else if lower.contains("could not resolve") {
        "无法解析主机名"
    } else if lower.contains("connection refused") {
        "连接被拒绝"
    } else {
        "SSH 执行失败"
    };
    let detail: String = crate::diagnostics::sanitize_text(t.trim()).chars().take(300).collect();
    if detail.is_empty() { hint.to_string() } else { format!("{hint}（{detail}）") }
}

/// 执行只读采集（SSH 部分）。
pub fn run_inspect(cfg: &ConsoleConfig) -> AliyunInspect {
    let start = Instant::now();
    let mut r = match run_ssh(cfg, AliyunOp::Inspect) {
        Ok(out) => {
            let mut r = parse_inspect(&out.stdout);
            if !r.ok {
                r.error = Some(ssh_error_text(&out));
            }
            r
        }
        Err(e) => AliyunInspect { error: Some(e), ..Default::default() },
    };
    r.ssh_ms = start.elapsed().as_millis() as u64;
    r.host = cfg.aliyun_host.clone();
    r.relay_port = cfg.relay_port;
    r.checked_at_ms = now_ms();
    r
}

/// 执行变更类白名单操作（Inspect 请使用 `run_inspect`）。
pub fn run_op(cfg: &ConsoleConfig, op: AliyunOp) -> AliyunActionResult {
    let start = Instant::now();
    let mut res = AliyunActionResult { op: op.name().into(), label: op.label_zh().into(), ..Default::default() };
    if !op.is_mutating() {
        res.message = "Inspect 请使用采集接口".into();
        return res;
    }
    match run_ssh(cfg, op) {
        Ok(out) => {
            let m = kv_map(&out.stdout);
            res.exit_code = out.status;
            res.timed_out = out.timed_out;
            res.ok = out.success() && m.get("__RC").map(|v| v == "0").unwrap_or(false);
            res.output = tidy_output(&out.combined());
            res.rmem_max = num(&m, "sysctl_rmem_max");
            res.wmem_max = num(&m, "sysctl_wmem_max");
            res.svc_active = m.get("svc_active").cloned().unwrap_or_default();
            res.relay_port_configured = num(&m, "relay_port");
            res.message = if res.ok {
                m.get("msg").cloned().unwrap_or_else(|| format!("{}完成", op.label_zh()))
            } else if let Some(err) = m.get("err") {
                crate::diagnostics::sanitize_text(err)
            } else {
                ssh_error_text(&out)
            };
        }
        Err(e) => res.message = e,
    }
    res.elapsed_ms = start.elapsed().as_millis() as u64;
    res
}

/// `/healthz` 响应体读取上限（4 KiB）：健康检查只应返回极短文本，超限即视为异常。
pub const HEALTH_BODY_LIMIT: usize = 4096;

const HEALTHY_WORDS: [&str; 6] = ["ok", "healthy", "pass", "up", "green", "alive"];

fn is_healthy_word(v: &str) -> bool {
    let v = v.trim().trim_end_matches(['.', '!']).to_ascii_lowercase();
    HEALTHY_WORDS.contains(&v.as_str())
}

/// 校验 `/healthz` 响应（纯函数）：返回 `(是否健康, 正文预览, 异常原因)`。
///
/// 仅当 HTTP 2xx、正文未超限、非空、不是 HTML 页面，且内容符合健康预期时才判为健康：
/// - JSON：`status` / `state` 为 ok/healthy/pass/up 等，或 `ok: true`；
/// - 纯文本：整体即为 ok/healthy/pass/up 等单词。
pub fn evaluate_health(status: u16, body: &[u8], over_limit: bool) -> (bool, String, Option<String>) {
    let text = String::from_utf8_lossy(body);
    let text = text.trim();
    let preview: String = text.chars().take(80).collect::<String>().trim().to_string();
    let fail = |why: String| (false, preview.clone(), Some(why));
    if !(200..300).contains(&status) {
        return fail(format!("HTTP {status}"));
    }
    if over_limit {
        return fail(format!("响应体超过 {} KiB 上限，不符合健康检查预期", HEALTH_BODY_LIMIT / 1024));
    }
    if text.is_empty() {
        return fail("响应体为空".into());
    }
    if text.starts_with('<') {
        return fail("返回了 HTML 页面而非健康检查结果".into());
    }
    if text.starts_with('{') {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
            return fail("响应 JSON 无法解析".into());
        };
        let healthy = ["status", "state"]
            .iter()
            .filter_map(|k| v.get(*k).and_then(|x| x.as_str()))
            .any(is_healthy_word)
            || v.get("ok").and_then(|x| x.as_bool()) == Some(true);
        return if healthy {
            (true, preview, None)
        } else {
            fail(format!("健康状态异常：{}", crate::diagnostics::sanitize_text(&preview)))
        };
    }
    if is_healthy_word(text) {
        (true, preview, None)
    } else {
        fail("响应内容不符合健康预期".into())
    }
}

/// 从本机直接请求 `https://<host>/healthz`（6 秒超时，跳过证书校验以兼容 IP 直连，不走系统代理）。
/// 响应体最多读取 `HEALTH_BODY_LIMIT` 字节，并校验内容符合健康预期。
///
/// 边界说明：这里**跳过证书校验**，所以结果只说明「该地址能连上并返回了健康内容」，
/// 不能证明对端身份或证书有效；停止 `tailscaled` 会断开本机经该中继的现有连接。
pub async fn check_relay_health(host: &str) -> HealthCheck {
    if !is_valid_host(host) {
        return HealthCheck { error: Some("主机地址非法".into()), ..Default::default() };
    }
    let url = format!("https://{host}/healthz");
    let client = match reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(6))
        .build()
    {
        Ok(c) => c,
        Err(e) => return HealthCheck { error: Some(format!("HTTPS 客户端初始化失败：{e}")), ..Default::default() },
    };
    let start = Instant::now();
    match client.get(&url).send().await {
        Ok(mut resp) => {
            let status = resp.status().as_u16();
            let mut body: Vec<u8> = Vec::new();
            let mut over_limit = resp.content_length().is_some_and(|n| n > HEALTH_BODY_LIMIT as u64);
            let mut read_error = None;
            while !over_limit {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        let room = HEALTH_BODY_LIMIT - body.len();
                        if chunk.len() > room {
                            body.extend_from_slice(&chunk[..room]);
                            over_limit = true;
                        } else {
                            body.extend_from_slice(&chunk);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        read_error = Some(if e.is_timeout() { "读取响应超时".to_string() } else { format!("读取响应失败：{e}") });
                        break;
                    }
                }
            }
            let (ok, preview, why) = evaluate_health(status, &body, over_limit);
            let error = read_error.or(why);
            HealthCheck {
                ok: ok && error.is_none(),
                status: Some(status),
                ms: start.elapsed().as_millis() as u64,
                body: preview,
                error,
            }
        }
        Err(e) => HealthCheck {
            ok: false,
            status: None,
            ms: start.elapsed().as_millis() as u64,
            body: String::new(),
            error: Some(if e.is_timeout() { "请求超时（6 秒）".into() } else { format!("请求失败：{e}") }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSPECT_OUT: &str = "net_if=eth0\nsvc_active=active\nsvc_enabled=enabled\nudp_listen_count=4\nudp_listen_proc=tailscaled\nts_pid=2265394\nclk_tck=100\nnet1=1000000000 4585254262 6368699791\nnet2=3000000000 4587754262 6373699791\ncpu_ticks=1000 1004\nts_rss_kb=39432\nloadavg=0.10 0.04 0.01\nncpu=2\nmem_total_kb=1651712\nmem_avail_kb=983040\nudp_hdr=Udp: InDatagrams NoPorts InErrors OutDatagrams RcvbufErrors SndbufErrors InCsumErrors IgnoredMulti MemErrors\nudp_val=Udp: 562164 676 3 519858 2 1 0 0 0\nsysctl_rmem_max=7500000\nsysctl_wmem_max=7500000\nsysctl_rmem_default=1048576\nsysctl_wmem_default=1048576\ntuning_file=1\nts_version=1.104.7\nrelay_port=40000\nrelay_endpoints=203.0.113.20:40000\nuptime_s=10886400.12\n__RC=0\n";

    #[test]
    fn parses_inspect_output() {
        let r = parse_inspect(INSPECT_OUT);
        assert!(r.ok);
        assert_eq!(r.svc_active, "active");
        assert!(r.udp_listening);
        assert_eq!(r.rx_mbps, Some(10.0)); // 2.5 MB / 2 s
        assert_eq!(r.tx_mbps, Some(20.0)); // 5 MB / 2 s
        assert_eq!(r.ts_cpu_pct, Some(2.0)); // 4 ticks / 100 / 2s
        assert_eq!(r.ts_rss_mb, Some(38.51));
        assert_eq!(r.mem_avail_mib, Some(960));
        assert_eq!(r.udp.in_errors, Some(3));
        assert_eq!(r.udp.rcvbuf_errors, Some(2));
        assert_eq!(r.udp.sndbuf_errors, Some(1));
        assert_eq!(r.udp.no_ports, Some(676));
        assert!(r.tuning_applied && r.tuning_file);
        assert!(r.relay_configured);
        assert_eq!(r.relay_endpoints, "203.0.113.20:40000");
    }

    #[test]
    fn default_buffers_not_tuned() {
        let out = INSPECT_OUT.replace("sysctl_rmem_max=7500000", "sysctl_rmem_max=212992");
        let r = parse_inspect(&out);
        assert!(!r.tuning_applied);
        assert_eq!(r.rmem_max, Some(DEFAULT_BUFFER));
    }

    #[test]
    fn whitelist_enum_rejects_arbitrary_strings() {
        assert_eq!(AliyunOp::from_name("Inspect"), Some(AliyunOp::Inspect));
        assert_eq!(AliyunOp::from_name("RevertUdpTuning"), Some(AliyunOp::RevertUdpTuning));
        for bad in ["inspect", "Inspect; reboot", "rm -rf /", "StartRelay && ufw disable", ""] {
            assert_eq!(AliyunOp::from_name(bad), None, "{bad:?}");
        }
        // serde 反序列化同样只接受精确枚举名
        assert!(serde_json::from_str::<AliyunOp>("\"StartRelay\"").is_ok());
        assert!(serde_json::from_str::<AliyunOp>("\"sudo reboot\"").is_err());
        assert!(serde_json::from_str::<AliyunOp>("{\"cmd\":\"ls\"}").is_err());
        assert_eq!(AliyunOp::ALL.len(), 6);
    }

    #[test]
    fn scripts_never_touch_protected_services() {
        let forbidden = [
            "ufw", "nginx", "docker", "uvicorn", "resolv", "certbot", "systemctl enable", "systemctl disable",
            "reboot", "shutdown", "iptables", "nft ", "authorized_keys", "id_rsa", "id_ed25519", "/etc/ssh",
        ];
        for op in AliyunOp::ALL {
            let s = expand(op.script("203.0.113.20", 40000).unwrap()).to_lowercase();
            for f in forbidden {
                assert!(!s.contains(f), "{:?} 脚本包含禁止内容 {f}", op);
            }
            assert!(!s.contains("{host}") && !s.contains("{port}"), "占位符必须全部替换");
        }
        let start = AliyunOp::StartRelay.script("203.0.113.20", 40000).unwrap();
        assert!(start.contains("--relay-server-port=40000"));
        assert!(start.contains("--relay-server-static-endpoints=\"203.0.113.20:40000\""));
        let apply = AliyunOp::ApplyUdpTuning.script("203.0.113.20", 40000).unwrap();
        assert!(apply.contains("net.core.rmem_max = 7500000"));
        let revert = AliyunOp::RevertUdpTuning.script("203.0.113.20", 40000).unwrap();
        assert!(!revert.contains("212992"), "回滚不得硬写默认缓冲值");
        // 只读采集不得包含任何写操作
        let inspect = AliyunOp::Inspect.script("203.0.113.20", 40000).unwrap();
        for w in ["systemctl start", "systemctl stop", "systemctl restart", "tailscale set", "tee ", "rm -f", "sysctl -w", "sysctl -p"] {
            assert!(!inspect.contains(w), "Inspect 不得包含 {w}");
        }
    }

    #[test]
    fn script_rejects_bad_host() {
        assert!(AliyunOp::StartRelay.script("1.2.3.4\"; reboot; echo \"", 40000).is_err());
        assert!(AliyunOp::StartRelay.script("203.0.113.20", 0).is_err());
    }

    #[test]
    fn base64_roundtrip_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode("中".as_bytes()), "5Lit");
        let rc = remote_command("echo hi");
        assert!(rc.starts_with("bash -c \"$(echo "));
        let b64 = rc.trim_start_matches("bash -c \"$(echo ").trim_end_matches(" | base64 -d)\"");
        assert!(b64.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '='));
    }

    #[test]
    fn ssh_args_never_contain_key_material() {
        let cfg = ConsoleConfig {
            ssh_key_path: r"C:\Users\alice\.ssh\id_ed25519".into(),
            ..ConsoleConfig::default()
        };
        let args = ssh_args(&cfg, "bash -c x").unwrap();
        assert!(args.contains(&"ConnectTimeout=6".to_string()));
        assert!(args.contains(&"BatchMode=yes".to_string()));
        // 未知主机一律拒绝，不再静默接受
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_string()));
        assert!(args.iter().all(|a| !a.contains("accept-new")));
        assert!(args.iter().all(|a| !a.contains("PRIVATE KEY")));
        assert_eq!(args.last().unwrap(), "bash -c x");
    }

    #[test]
    fn ssh_client_is_never_taken_from_path() {
        match ssh_exe() {
            Ok(path) => {
                let lower = path.to_lowercase();
                assert!(lower.ends_with(r"\system32\openssh\ssh.exe"), "{path}");
            }
            Err(err) => assert!(err.contains("OpenSSH"), "{err}"),
        }
    }

    #[test]
    fn missing_key_path_reports_clear_hint() {
        // 默认配置不带私钥路径：SSH 调用必须直接报错并提示填写 sshKeyPath
        let cfg = ConsoleConfig::default();
        let err = ssh_args(&cfg, "bash -c x").unwrap_err();
        assert!(err.contains("sshKeyPath"), "{err}");
        let err = run_ssh(&cfg, AliyunOp::Inspect).unwrap_err();
        assert!(err.contains("sshKeyPath"), "{err}");
    }

    #[test]
    fn apply_udp_refuses_foreign_config_and_saves_verified_baseline_first() {
        let apply = expand(AliyunOp::ApplyUdpTuning.script("203.0.113.20", 40000).unwrap());
        assert!(apply.contains(&format!("B={BASELINE_FILE}")));
        // 目标文件已存在且首行不是本工具归属标记时，必须报错拒绝覆盖
        let guard = apply.find("HEAD=$(sudo -n head -n 1 \"$F\"").expect("先读取目标文件首行");
        let refuse = apply.find("拒绝覆盖他人配置").expect("拒绝覆盖他人配置");
        let tune = apply.find("sudo -n tee \"$F\"").expect("写入调优文件");
        assert!(guard < refuse && refuse < tune, "归属检查必须发生在写入之前");
        assert!(apply.contains(TUNING_FILE_MARKER), "写入内容必须带归属标记");
        // 基线已存在时保留，不覆盖；旧版已调优（调优文件存在、无基线）时不把调优值误存为原值
        let keep = apply.find("if sudo -n test -f \"$B\"; then").expect("先判断基线是否存在");
        let skip = apply.find("elif [ -f \"$F\" ]; then").expect("调优文件已存在时跳过");
        let save = apply.find("sudo -n tee \"$B\"").expect("写入基线");
        let verify = apply.find("基线回读校验失败").expect("写入后回读校验基线");
        let sysctl = apply.find("sudo -n sysctl -p").expect("应用调优");
        assert!(keep < skip && skip < save && save < verify && verify < tune && tune < sysctl,
            "必须先保存并校验基线，再应用调优");
        // 4 个参数的实测原值全部读取并校验为纯数字
        assert!(apply.contains("for k in rmem_max wmem_max rmem_default wmem_default; do\n    v=$(cat /proc/sys/net/core/$k"));
        assert!(apply.contains("*[!0-9]*) echo \"err=读取"));
        // 基线不放在 /etc/sysctl.d，避免开机被当作配置加载
        assert!(!BASELINE_FILE.starts_with("/etc/sysctl"));
    }

    #[test]
    fn revert_udp_requires_valid_baseline_and_never_touches_foreign_config() {
        let revert = expand(AliyunOp::RevertUdpTuning.script("203.0.113.20", 40000).unwrap());
        assert!(revert.contains(&format!("B={BASELINE_FILE}")));
        // 缺少基线：直接报错，既不删文件也不写回任何缓冲值
        let missing = revert.find("if ! sudo -n test -f \"$B\"; then").expect("先判断基线是否存在");
        let missing_err = revert.find("未找到原值基线").expect("缺基线时报错");
        let read = revert.find("BL=$(sudo -n cat \"$B\"").expect("读取基线");
        let invalid = revert.find("原值基线内容无效").expect("基线非法时报错");
        let foreign = revert.find("拒绝删除他人配置").expect("拒绝删除他人配置");
        let use_bl = revert
            .find("R=$(bl rmem_max); W=$(bl wmem_max); RD=$(bl rmem_default); WD=$(bl wmem_default); SRC=baseline")
            .expect("按基线还原");
        let remove = revert.find("sudo -n rm -f \"$F\"").expect("删除调优文件");
        let write_back = revert
            .find("sudo -n sysctl -w net.core.rmem_max=$R net.core.wmem_max=$W net.core.rmem_default=$RD net.core.wmem_default=$WD")
            .expect("以变量写回");
        assert!(missing < missing_err && missing_err < read && read < invalid && invalid < foreign
            && foreign < use_bl && use_bl < remove && remove < write_back,
            "必须先确认基线有效、文件归属本工具，再删除并按基线写回");
        // 绝不出现硬写默认值或“默认兜底”的分支
        assert!(!revert.contains("212992"), "回滚不得硬写默认缓冲值");
        assert!(!revert.contains("SRC=default"), "回滚不得回退到默认值");
        assert!(revert.contains("echo \"restore_source=$SRC\""));
    }

    #[test]
    fn healthz_body_must_match_expectation() {
        assert_eq!(evaluate_health(200, br#"{"status":"ok"}"#, false), (true, r#"{"status":"ok"}"#.to_string(), None));
        assert!(evaluate_health(200, b"OK\n", false).0);
        assert!(evaluate_health(204, b"healthy", false).0);
        assert!(evaluate_health(200, br#"{"ok":true}"#, false).0);
        // 任意 2xx 空白 / HTML 报错页 / 异常状态都不能算绿灯
        let (ok, _, why) = evaluate_health(200, b"   \r\n", false);
        assert!(!ok && why.unwrap().contains("为空"));
        let (ok, _, why) = evaluate_health(200, b"<html><body>502 Bad Gateway</body></html>", false);
        assert!(!ok && why.unwrap().contains("HTML"));
        assert!(!evaluate_health(200, br#"{"status":"error","reason":"backend down"}"#, false).0);
        assert!(!evaluate_health(200, br#"{"status":"ok""#, false).0);
        assert!(!evaluate_health(200, b"Service Unavailable", false).0);
        let (ok, _, why) = evaluate_health(503, br#"{"status":"ok"}"#, false);
        assert!(!ok && why.unwrap().contains("503"));
    }

    #[test]
    fn healthz_body_limit_is_enforced() {
        assert_eq!(HEALTH_BODY_LIMIT, 4096);
        let (ok, _, why) = evaluate_health(200, br#"{"status":"ok"}"#, true);
        assert!(!ok && why.unwrap().contains("4 KiB"));
        let big = vec![b'o'; HEALTH_BODY_LIMIT];
        let (ok, preview, _) = evaluate_health(200, &big, false);
        assert!(!ok);
        assert_eq!(preview.len(), 80, "正文预览截断到 80 字符");
    }
}
