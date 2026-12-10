//! 本机服务状态查询 + 白名单动作（免 UAC 计划任务 / 回退一次性 UAC）执行与真实回执轮询。

use crate::config_store::{last_action_file, is_valid_local_url, ConsoleConfig, OSMIUM_PROFILE};
use crate::proc_util::{self, now_ms, CmdOutput};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const SERVICE_OSMIUM: &str = "OsmiumSvc";
pub const SERVICE_APOLLO: &str = "ApolloService";
pub const SERVICE_TAILSCALE: &str = "Tailscale";
pub const SERVICE_GAMEVIEWER: &str = "GameViewerService";
pub const STREAM_PORTS: [u16; 4] = [47984, 47989, 47990, 48010];
pub const VDA_NAME: &str = "SudoMaker Virtual Display Adapter";
pub const TASK_START_OSMIUM: &str = "RemoteStream-StartOsmium";
pub const TASK_START_APOLLO: &str = "RemoteStream-StartApollo";
pub const TASK_STOP: &str = "RemoteStream-Stop";
pub const TASK_RESTART_TS: &str = "RemoteStream-RestartTailscale";
pub const TASK_NAMES: [&str; 4] = [TASK_START_OSMIUM, TASK_START_APOLLO, TASK_STOP, TASK_RESTART_TS];

/// 动作回执最长等待时间。
pub const ACTION_POLL_TIMEOUT: Duration = Duration::from_secs(30);

const ACTION_SCRIPT: &str = "remote-action.ps1";
const TASK_SCRIPT: &str = "install-tasks.ps1";

const SC_TIMEOUT: Duration = Duration::from_secs(5);

// ------------------------------------------------------------------ 白名单动作

/// 只允许 4 个本机管理员动作，前端字符串必须精确匹配。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalAction {
    StartOsmium,
    StartApollo,
    Stop,
    RestartTailscale,
}

impl LocalAction {
    pub const ALL: [LocalAction; 4] = [Self::StartOsmium, Self::StartApollo, Self::Stop, Self::RestartTailscale];

    pub fn start_for_engine(engine: &str) -> Self {
        if engine == "apollo" { Self::StartApollo } else { Self::StartOsmium }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "start-osmium" => Some(Self::StartOsmium),
            "start" | "start-apollo" => Some(Self::StartApollo),
            "stop" => Some(Self::Stop),
            "restart-tailscale" => Some(Self::RestartTailscale),
            _ => None,
        }
    }
    pub fn script_arg(self) -> &'static str {
        match self {
            Self::StartOsmium => "start-osmium",
            Self::StartApollo => "start-apollo",
            Self::Stop => "stop",
            Self::RestartTailscale => "restart-tailscale",
        }
    }
    pub fn task_name(self) -> &'static str {
        match self {
            Self::StartOsmium => TASK_START_OSMIUM,
            Self::StartApollo => TASK_START_APOLLO,
            Self::Stop => TASK_STOP,
            Self::RestartTailscale => TASK_RESTART_TS,
        }
    }
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::StartOsmium => "一键启动 Osmium",
            Self::StartApollo => "一键启动 Apollo",
            Self::Stop => "一键停止远程",
            Self::RestartTailscale => "重启 Tailscale",
        }
    }
}

// ------------------------------------------------------------------ 数据结构

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub name: String,
    pub label: String,
    pub exists: bool,
    /// running / stopped / start_pending / stop_pending / paused / unknown / not_found
    pub state: String,
    pub state_code: u32,
    /// manual / auto / disabled / boot / system / unknown
    pub start_type: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortInfo {
    pub port: u16,
    pub listening: bool,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub name: String,
    pub found: bool,
    pub ok: bool,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub name: String,
    pub action: String,
    pub registered: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LastAction {
    pub request_id: String,
    pub action: String,
    pub status: String,
    pub exit_code: Option<i64>,
    pub message: String,
    pub started_at_ms: u64,
    pub started_at: String,
    pub finished_at: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OsmiumRuntimeInfo {
    pub service_auto_start: Option<bool>,
    pub service_data_dir: String,
    pub service_profile_ready: bool,
    pub process_count: u32,
    pub session0_count: u32,
    pub interactive_count: u32,
    pub install_dir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalStatus {
    pub services: Vec<ServiceInfo>,
    pub ports: Vec<PortInfo>,
    /// 端口查询是否成功；为 false 时 `ports` 中的未监听不可信
    pub ports_checked: bool,
    pub virtual_display: DeviceInfo,
    pub osmium_runtime: OsmiumRuntimeInfo,
    pub tasks: Vec<TaskInfo>,
    pub tasks_ready: bool,
    pub last_action: Option<LastAction>,
    pub checked_at_ms: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionOutcome {
    pub ok: bool,
    pub action: String,
    pub label: String,
    /// task（免 UAC 计划任务）/ uac（一次性 UAC 提权）
    pub via: String,
    /// ok / error / timeout / cancelled / failed / busy / unprotected（未部署到受保护目录，拒绝提权）
    pub status: String,
    pub exit_code: Option<i64>,
    pub message: String,
    pub elapsed_ms: u64,
    pub services: Vec<ServiceInfo>,
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskOpResult {
    pub ok: bool,
    pub cancelled: bool,
    pub message: String,
    pub tasks: Vec<TaskInfo>,
    pub tasks_ready: bool,
}

// ------------------------------------------------------------------ 解析函数（可单测）

fn state_name(code: u32) -> &'static str {
    match code {
        1 => "stopped",
        2 => "start_pending",
        3 => "stop_pending",
        4 => "running",
        5 => "continue_pending",
        6 => "pause_pending",
        7 => "paused",
        _ => "unknown",
    }
}

fn start_type_name(code: u32) -> &'static str {
    match code {
        0 => "boot",
        1 => "system",
        2 => "auto",
        3 => "manual",
        4 => "disabled",
        _ => "unknown",
    }
}

/// 解析 `sc query` / `sc qc` 中形如 `KEY : 4  RUNNING` 的行，返回数值代码。
pub fn parse_sc_field(output: &str, key: &str) -> Option<u32> {
    output.lines().find_map(|line| {
        let t = line.trim();
        if !t.starts_with(key) {
            return None;
        }
        let (_, rest) = t.split_once(':')?;
        rest.split_whitespace().next()?.parse::<u32>().ok()
    })
}

/// 解析 `netstat -ano -p tcp`，返回指定端口的监听状态。
pub fn parse_netstat_listening(output: &str, ports: &[u16]) -> Vec<PortInfo> {
    let mut result: Vec<PortInfo> = ports
        .iter()
        .map(|p| PortInfo { port: *p, listening: false, pid: None })
        .collect();
    for line in output.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || !cols[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        let state = cols[3];
        let is_listen = state.eq_ignore_ascii_case("LISTENING") || state == "侦听" || state.eq_ignore_ascii_case("LISTEN");
        if !is_listen {
            continue;
        }
        let Some(port) = cols[1].rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) else {
            continue;
        };
        if let Some(entry) = result.iter_mut().find(|e| e.port == port) {
            entry.listening = true;
            if entry.pid.is_none() {
                entry.pid = cols.get(4).and_then(|p| p.parse::<u32>().ok());
            }
        }
    }
    result
}

/// 解析 `pnputil /enum-devices /class Display` 输出（兼容英文与简体中文标签）。
pub fn parse_pnputil_device(output: &str, device_name: &str) -> DeviceInfo {
    let mut info = DeviceInfo { name: device_name.to_string(), ..Default::default() };
    let normalized = output.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        if !block.contains(device_name) {
            continue;
        }
        info.found = true;
        for line in block.lines() {
            let Some((key, value)) = line.split_once(':').or_else(|| line.split_once('：')) else {
                continue;
            };
            let key = key.trim();
            if key.eq_ignore_ascii_case("Status") || key == "状态" {
                let v = value.trim().to_string();
                info.ok = v.eq_ignore_ascii_case("Started") || v.contains("已启动") || v.eq_ignore_ascii_case("OK");
                info.status = v;
            }
        }
        if info.status.is_empty() {
            info.status = "未知".into();
        }
        break;
    }
    if !info.found {
        info.status = "未找到设备".into();
    }
    info
}

/// 读取并解析 last-action.json（容忍 BOM / 半截文件，失败返回 None）。
pub fn read_last_action(path: &Path) -> Option<LastAction> {
    let bytes = std::fs::read(path).ok()?;
    let text = proc_util::decode_console_bytes(&bytes);
    serde_json::from_str::<LastAction>(text.trim()).ok()
}

/// 判断动作回执是否为本次请求的最终结果。
pub fn is_final_record(
    record: &LastAction,
    previous: Option<&LastAction>,
    action: LocalAction,
    expect_request_id: Option<&str>,
    submitted_at_ms: u64,
) -> bool {
    if LocalAction::parse(&record.action) != Some(action) || record.status == "running" || record.status.is_empty() {
        return false;
    }
    if let Some(id) = expect_request_id {
        return record.request_id == id;
    }
    if record.request_id.is_empty() || record.started_at_ms < submitted_at_ms || record.started_at_ms == 0 {
        return false;
    }
    match previous {
        Some(prev) => !(prev.request_id == record.request_id && prev.started_at == record.started_at),
        None => true,
    }
}

pub fn service_inactive(state: &str) -> bool {
    matches!(state, "stopped" | "not_found")
}

/// 根据动作检查服务真实状态是否符合预期。
pub fn services_match_expectation(action: LocalAction, services: &[ServiceInfo]) -> bool {
    let state = |name: &str| {
        services
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.state.as_str())
            .unwrap_or("unknown")
    };
    match action {
        LocalAction::StartOsmium => state(SERVICE_OSMIUM) == "running"
            && state(SERVICE_TAILSCALE) == "running" && service_inactive(state(SERVICE_APOLLO)),
        LocalAction::StartApollo => state(SERVICE_APOLLO) == "running"
            && state(SERVICE_TAILSCALE) == "running" && service_inactive(state(SERVICE_OSMIUM)),
        LocalAction::Stop => [SERVICE_APOLLO, SERVICE_OSMIUM, SERVICE_TAILSCALE]
            .into_iter().all(|name| service_inactive(state(name))),
        LocalAction::RestartTailscale => state(SERVICE_TAILSCALE) == "running",
    }
}

// ------------------------------------------------------------------ 查询

fn sc(args: &[&str]) -> Option<CmdOutput> {
    proc_util::run("sc.exe", args, SC_TIMEOUT).ok()
}

pub fn query_service(name: &str, label: &str) -> ServiceInfo {
    let mut info = ServiceInfo {
        name: name.into(),
        label: label.into(),
        state: "unknown".into(),
        start_type: "unknown".into(),
        ..Default::default()
    };
    match sc(&["query", name]) {
        Some(out) => match parse_sc_field(&out.stdout, "STATE") {
            Some(code) => {
                info.exists = true;
                info.state_code = code;
                info.state = state_name(code).into();
            }
            None => {
                // 1060 = 服务不存在
                if out.status == Some(1060) || out.stdout.contains("1060") {
                    info.state = "not_found".into();
                }
            }
        },
        None => {}
    }
    if info.exists {
        if let Some(out) = sc(&["qc", name]) {
            if let Some(code) = parse_sc_field(&out.stdout, "START_TYPE") {
                info.start_type = start_type_name(code).into();
            }
        }
    }
    info
}

pub fn query_core_services() -> Vec<ServiceInfo> {
    vec![
        query_service(SERVICE_OSMIUM, "Osmium 串流服务"),
        query_service(SERVICE_APOLLO, "Apollo 串流服务"),
        query_service(SERVICE_TAILSCALE, "Tailscale 服务"),
    ]
}

pub fn query_all_services() -> Vec<ServiceInfo> {
    let mut v = query_core_services();
    v.push(query_service(SERVICE_GAMEVIEWER, "其他远程服务（GameViewer）"));
    v
}

/// 由 netstat 结果得出端口状态；第二项表示查询是否完整成功（失败、超时或输出被截断均为 false）。
fn ports_from_output(output: Option<&CmdOutput>) -> (Vec<PortInfo>, bool) {
    let ports = parse_netstat_listening(output.map_or("", |o| o.stdout.as_str()), &STREAM_PORTS);
    (ports, output.is_some_and(|o| o.success() && !o.truncated))
}

pub fn query_ports() -> (Vec<PortInfo>, bool) {
    let result = proc_util::run("netstat.exe", &["-ano", "-p", "tcp"], Duration::from_secs(6));
    ports_from_output(result.as_ref().ok())
}

pub fn query_virtual_display() -> DeviceInfo {
    match proc_util::run("pnputil.exe", &["/enum-devices", "/class", "Display"], Duration::from_secs(6)) {
        Ok(out) => parse_pnputil_device(&out.stdout, VDA_NAME),
        Err(e) => DeviceInfo { name: VDA_NAME.into(), found: false, ok: false, status: e },
    }
}

/// 计划任务三态：`Some(true)` 已注册，`Some(false)` 明确不存在，`None` 查询失败。
/// schtasks 对“不存在”和其他错误都返回 1，只能按错误文本精确区分；无法识别时一律视为查询失败。
fn task_registration(output: Option<&CmdOutput>) -> Option<bool> {
    let out = output?;
    if out.success() { return Some(true); }
    if out.timed_out || out.status != Some(1) { return None; }
    let error = out.combined().to_lowercase();
    match error.trim() {
        "error: the system cannot find the file specified." |
        "错误: 系统找不到指定的文件。" | "错误：系统找不到指定的文件。" => Some(false),
        _ => None,
    }
}

pub fn is_task_registered(name: &str) -> Option<bool> {
    let result = proc_util::run("schtasks.exe", &["/Query", "/TN", name], Duration::from_secs(6));
    task_registration(result.as_ref().ok())
}

fn tasks_match(tasks: &[TaskInfo], registered: bool) -> bool {
    tasks.len() == TASK_NAMES.len() && tasks.iter().all(|t| t.registered == Some(registered))
}

pub fn query_tasks() -> Vec<TaskInfo> {
    LocalAction::ALL
        .iter()
        .map(|a| TaskInfo {
            name: a.task_name().into(),
            action: a.script_arg().into(),
            registered: is_task_registered(a.task_name()),
        })
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct OsmiumProbe {
    service_auto_start: Option<bool>,
    service_data_dir: Option<String>,
    process_count: u32,
    session0_count: u32,
}

pub fn query_osmium_runtime(cfg: &ConsoleConfig) -> OsmiumRuntimeInfo {
    // Get-Process 仅读取会话编号，普通用户不需要访问 SYSTEM 进程的命令行。
    const PROBE: &str = r#"
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$auto = $null
$dir = $null
$key = Get-Item -LiteralPath 'HKLM:\SOFTWARE\Osmium' -ErrorAction SilentlyContinue
if ($key) {
    $dir = $key.GetValue('ServiceDataDir')
    if (($key.GetValueNames() -contains 'ServiceAutoStart') -and $key.GetValueKind('ServiceAutoStart') -eq 'DWord') {
        $auto = $key.GetValue('ServiceAutoStart') -eq 1
    }
}
$procs = @(Get-Process -Name Osmium -ErrorAction SilentlyContinue)
@{
    serviceAutoStart = $auto
    serviceDataDir = $dir
    processCount = $procs.Count
    session0Count = @($procs | Where-Object SessionId -eq 0).Count
} | ConvertTo-Json -Compress
"#;
    let mut cmd = proc_util::new_command(powershell_exe());
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", PROBE]);
    let probe: OsmiumProbe = proc_util::run_with_timeout(cmd, Duration::from_secs(6))
        .ok().filter(|out| out.success())
        .and_then(|out| serde_json::from_str(out.stdout.trim()).ok())
        .unwrap_or_default();
    let service_data_dir = probe.service_data_dir.filter(|dir| !dir.trim().is_empty())
        .unwrap_or_else(|| OSMIUM_PROFILE.into());
    let dir = PathBuf::from(&service_data_dir);
    let service_profile_ready = ["osmium_identity.svc.dat", "osmium_account_session.svc.dat"]
        .into_iter().all(|name| dir.join(name).is_file());
    OsmiumRuntimeInfo {
        service_auto_start: probe.service_auto_start,
        service_data_dir,
        service_profile_ready,
        process_count: probe.process_count,
        session0_count: probe.session0_count,
        interactive_count: probe.process_count.saturating_sub(probe.session0_count),
        install_dir: cfg.osmium_install_dir.clone(),
    }
}

pub fn query_status(cfg: &ConsoleConfig) -> LocalStatus {
    let start = Instant::now();
    // 端口、虚拟屏、计划任务互不依赖，并行查询以缩短总耗时
    let ports_h = thread::spawn(query_ports);
    let vda_h = thread::spawn(query_virtual_display);
    let tasks_h = thread::spawn(query_tasks);
    let (services, osmium_runtime) = thread::scope(|s| {
        let runtime = s.spawn(|| query_osmium_runtime(cfg));
        (query_all_services(), runtime.join().unwrap_or_default())
    });
    let (ports, ports_checked) = ports_h.join().unwrap_or_else(|_| ports_from_output(None));
    let virtual_display = vda_h.join().unwrap_or_default();
    let tasks = tasks_h.join().unwrap_or_default();
    let tasks_ready = tasks_match(&tasks, true) && check_or_run_tasks("-CheckAction", "all");
    LocalStatus {
        services,
        ports,
        ports_checked,
        virtual_display,
        osmium_runtime,
        tasks,
        tasks_ready,
        last_action: last_action_file().as_deref().and_then(read_last_action),
        checked_at_ms: now_ms(),
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

// ------------------------------------------------------------------ 动作执行

static REQ_COUNTER: AtomicU64 = AtomicU64::new(1);

fn new_request_id() -> String {
    let n = REQ_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("rc-{:x}-{:x}-{n}", now_ms(), std::process::id())
}

fn powershell_exe() -> PathBuf {
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

        let mut buf = [0; 260];
        // GetSystemDirectoryW writes at most buf.len() UTF-16 code units.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len > 0 && len < buf.len() {
            return PathBuf::from(OsString::from_wide(&buf[..len]))
                .join(r"WindowsPowerShell\v1.0\powershell.exe");
        }
    }
    // 路径解析失败时避免走 PATH 搜索。
    PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
}

fn looks_cancelled(out: &CmdOutput) -> bool {
    let text = out.combined();
    out.status == Some(1223)
        || text.contains("取消")
        || text.to_ascii_lowercase().contains("canceled")
        || text.to_ascii_lowercase().contains("cancelled")
}

/// 只认 EXE 目录下的固定路径，拒绝把符号链接、目录联接或其他重解析点当作脚本。
fn script_in_app(exe_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let root = exe_dir.canonicalize().map_err(|e| format!("无法定位程序目录：{e}"))?;
    let relative = Path::new("console").join("scripts").join(name);
    let expected = root.join(&relative);
    let script = exe_dir.join(relative);
    let error = || format!("找不到程序自带脚本或路径不安全：{}", script.display());
    for path in [expected.parent().and_then(Path::parent), expected.parent(), Some(&expected)]
        .into_iter().flatten()
    {
        let metadata = std::fs::symlink_metadata(path).map_err(|_| error())?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(error());
            }
        }
        if metadata.file_type().is_symlink() {
            return Err(error());
        }
    }
    let resolved = script.canonicalize().map_err(|_| error())?;
    if !resolved.starts_with(&root) || !resolved.is_file() || resolved != expected {
        return Err(error());
    }
    Ok(script)
}

fn app_script(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位可执行文件：{e}"))?;
    let dir = exe.parent().ok_or("无法定位程序目录")?;
    script_in_app(dir, name)
}

/// 未部署到受保护安装目录时给出的统一提示。
pub const PROTECTED_DIR_HINT: &str = "当前程序不在受保护的安装目录（如 Program Files 子目录）下，\
已拒绝从普通用户可写目录提权执行动作脚本。请让管理员把完整目录部署到受保护的 Program Files 子目录，\
并在「日志与诊断」页注册免 UAC 计划任务后再执行启停。";

/// 逐段比较路径前缀（Windows 路径不区分大小写）。
fn path_starts_with_ci(path: &Path, prefix: &Path) -> bool {
    let mut rest = path.components();
    for want in prefix.components() {
        let Some(have) = rest.next() else { return false };
        if !have.as_os_str().to_string_lossy().eq_ignore_ascii_case(&want.as_os_str().to_string_lossy()) {
            return false;
        }
    }
    true
}

/// 读取系统已知文件夹中的 Program Files（不信任可被用户改写的环境变量）。
#[cfg(windows)]
fn program_files_dir() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{CSIDL_PROGRAM_FILES, SHGFP_TYPE_CURRENT, SHGetFolderPathW};

    let mut buf = [0u16; 260];
    // SAFETY: 缓冲区长度与 pszpath 的容量一致，调用方保证以 NUL 结尾。
    let hr = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_PROGRAM_FILES as i32,
            std::ptr::null_mut(),
            SHGFP_TYPE_CURRENT as u32,
            buf.as_mut_ptr(),
        )
    };
    if hr != 0 {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0)?;
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..len])))
}

#[cfg(not(windows))]
fn program_files_dir() -> Option<PathBuf> {
    None
}

/// 目标路径所在卷是否为固定磁盘（GetDriveTypeW 返回 3）。
#[cfg(windows)]
fn on_fixed_drive(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;

    let text = path.to_string_lossy();
    let root = if text.len() >= 2 && text.as_bytes().get(1) == Some(&b':') {
        format!("{}\\", &text[..2])
    } else {
        text.to_string()
    };
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: wide 以 NUL 结尾，GetDriveTypeW 只读取该字符串。
    unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
}

#[cfg(not(windows))]
fn on_fixed_drive(_path: &Path) -> bool {
    false
}

/// 提权执行动作脚本前，必须确认脚本位于受保护安装目录（Program Files，固定磁盘）内。
///
/// 便携目录对普通用户可写，任何人都能改写其中的 PowerShell 脚本；一旦管理员点了 UAC，
/// 等于用管理员权限执行了别人可以随意修改的代码。因此未部署到受保护目录时一律拒绝提权，
/// 要求先部署并注册免 UAC 计划任务。
pub fn assert_protected_install_dir(script: &Path) -> Result<(), String> {
    let root = program_files_dir().ok_or_else(|| "无法定位受保护的 Program Files 目录，已拒绝提权。".to_string())?;
    if !on_fixed_drive(&root) {
        return Err(PROTECTED_DIR_HINT.into());
    }
    let resolved = script.canonicalize().map_err(|e| format!("无法确认动作脚本路径：{e}"))?;
    if !path_starts_with_ci(&resolved, &root) {
        return Err(PROTECTED_DIR_HINT.into());
    }
    Ok(())
}

fn check_or_run_tasks(option: &str, action: &str) -> bool {
    let Ok(script) = app_script(TASK_SCRIPT) else { return false };
    let mut cmd = proc_util::new_command(powershell_exe());
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .args([option, action]);
    proc_util::run_with_timeout(cmd, Duration::from_secs(10)).is_ok_and(|out| out.success())
}

/// 通过一次性 UAC（Start-Process -Verb RunAs）运行程序自带的 remote-action.ps1。
///
/// 仅当动作脚本位于受保护安装目录时才允许提权；便携目录（普通用户可写）一律拒绝。
fn launch_via_uac(action: LocalAction, request_id: &str) -> Result<(), (String, String)> {
    let script = app_script(ACTION_SCRIPT).map_err(|e| ("failed".into(), e))?;
    assert_protected_install_dir(&script).map_err(|e| ("unprotected".into(), e))?;
    let ps = powershell_exe();
    // 路径作为数据传给固定的 PowerShell 命令，避免安装路径中的引号被解释为脚本。
    let inner = r#"try {
        $quotedFile = '"' + $env:STREAM_RELAY_ACTION_FILE + '"'
        Start-Process -FilePath $env:STREAM_RELAY_SYSTEM_PS -Verb RunAs -WindowStyle Hidden -ArgumentList @('-NoProfile','-NonInteractive','-WindowStyle','Hidden','-ExecutionPolicy','Bypass','-File',$quotedFile,'-Action',$env:STREAM_RELAY_ACTION,'-RequestId',$env:STREAM_RELAY_REQUEST_ID) -ErrorAction Stop | Out-Null
        exit 0
    } catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1223 }"#;
    let mut cmd = proc_util::new_command(&ps);
    cmd.env("STREAM_RELAY_SYSTEM_PS", &ps)
        .env("STREAM_RELAY_ACTION_FILE", script)
        .env("STREAM_RELAY_ACTION", action.script_arg())
        .env("STREAM_RELAY_REQUEST_ID", request_id)
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", inner]);
    // 用户需要时间点击 UAC 确认，给足 120 秒
    let out = proc_util::run_with_timeout(cmd, Duration::from_secs(120)).map_err(|e| ("failed".to_string(), e))?;
    if out.success() {
        Ok(())
    } else if out.timed_out {
        Err(("timeout".into(), "等待 UAC 确认超时（120 秒）".into()))
    } else if looks_cancelled(&out) {
        Err(("cancelled".into(), "已取消 UAC 授权，动作未执行".into()))
    } else {
        Err(("failed".into(), format!("UAC 提权启动失败：{}", out.combined())))
    }
}

/// 执行白名单动作并轮询真实结果（最长 30 秒）。调用方负责防重入。
pub fn run_action(action: LocalAction) -> ActionOutcome {
    let start = Instant::now();
    let status_file = last_action_file();
    let previous = status_file.as_deref().and_then(read_last_action);

    let mut via = "task".to_string();
    let mut expect_id: Option<String> = None;
    let mut request_id = String::new();
    let mut fallback_note = String::new();

    let registered = is_task_registered(action.task_name());
    let submitted_at_ms = now_ms();
    let task_ok = registered == Some(true) && check_or_run_tasks("-RunAction", action.script_arg());
    if registered != Some(false) && !task_ok {
        fallback_note = "计划任务未通过校验或无法触发，改用单次 UAC。".into();
    }

    if !task_ok {
        via = "uac".into();
        request_id = new_request_id();
        if let Err((status, message)) = launch_via_uac(action, &request_id) {
            // 未部署到受保护目录时不会再走 UAC，回退说明会误导用户，这里只给出拒绝原因。
            let message = if status == "unprotected" { message } else { format!("{fallback_note}{message}") };
            return ActionOutcome {
                ok: false,
                action: action.script_arg().into(),
                label: action.label_zh().into(),
                via,
                status,
                exit_code: None,
                message,
                elapsed_ms: start.elapsed().as_millis() as u64,
                services: query_core_services(),
                request_id,
            };
        }
        expect_id = Some(request_id.clone());
    }

    // 轮询 last-action.json 回执
    let poll_start = Instant::now();
    let mut final_record: Option<LastAction> = None;
    while poll_start.elapsed() < ACTION_POLL_TIMEOUT {
        thread::sleep(Duration::from_millis(300));
        if let Some(rec) = status_file.as_deref().and_then(read_last_action) {
            if is_final_record(&rec, previous.as_ref(), action, expect_id.as_deref(), submitted_at_ms) {
                final_record = Some(rec);
                break;
            }
        }
    }

    let services = query_core_services();
    finish_action(action, via, request_id, fallback_note, final_record, services, start.elapsed().as_millis() as u64)
}

fn finish_action(action: LocalAction, via: String, request_id: String, fallback_note: String,
                 final_record: Option<LastAction>, services: Vec<ServiceInfo>, elapsed_ms: u64) -> ActionOutcome {
    let matches = services_match_expectation(action, &services);

    match final_record {
        Some(rec) => {
            let script_ok = rec.status == "ok";
            let ok = script_ok && matches;
            let mut message = format!("{fallback_note}{}", rec.message.trim());
            if script_ok && !matches {
                message.push_str("\n[注意] 脚本报告成功，但服务真实状态与预期不符，请刷新确认。");
            }
            ActionOutcome {
                ok,
                action: action.script_arg().into(),
                label: action.label_zh().into(),
                via,
                status: if ok { "ok".into() } else { "error".into() },
                exit_code: rec.exit_code,
                message,
                elapsed_ms,
                services,
                request_id: if rec.request_id.is_empty() { request_id } else { rec.request_id },
            }
        }
        None => ActionOutcome {
            ok: false,
            action: action.script_arg().into(),
            label: action.label_zh().into(),
            via,
            status: "timeout".into(),
            exit_code: None,
            message: format!("{fallback_note}动作已提交，{} 秒内未收到本次回执，结果待确认。", ACTION_POLL_TIMEOUT.as_secs()),
            elapsed_ms,
            services,
            request_id,
        },
    }
}

/// 注册或卸载固定的计划任务。
pub fn run_task_script(install: bool) -> TaskOpResult {
    let finish = |ok: bool, cancelled: bool, message: String| {
        let tasks = query_tasks();
        let tasks_ready = tasks_match(&tasks, true) && check_or_run_tasks("-CheckAction", "all");
        TaskOpResult { ok, cancelled, message, tasks, tasks_ready }
    };
    let script = match app_script(TASK_SCRIPT) {
        Ok(script) => script,
        Err(e) => return finish(false, false, e),
    };
    let mut cmd = proc_util::new_command(powershell_exe());
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(script);
    if !install {
        cmd.arg("-Uninstall");
    }
    match proc_util::run_with_timeout(cmd, Duration::from_secs(180)) {
        Ok(out) => {
            let tasks = query_tasks();
            let all = tasks_match(&tasks, true) && check_or_run_tasks("-CheckAction", "all");
            let none = tasks_match(&tasks, false);
            let achieved = out.success() && if install { all } else { none };
            let cancelled = !achieved && looks_cancelled(&out);
            let message = if achieved {
                if install { "4 个免 UAC 计划任务已注册，日常启停不再弹 UAC。".into() } else { "4 个计划任务已卸载。".into() }
            } else if cancelled {
                "已取消 UAC 授权，未做任何更改。".into()
            } else if out.timed_out {
                "等待脚本执行超时（180 秒）。".into()
            } else {
                format!("脚本执行未达到预期：{}", out.combined())
            };
            TaskOpResult { ok: achieved, cancelled, message, tasks_ready: all, tasks }
        }
        Err(e) => finish(false, false, e),
    }
}

/// 用默认浏览器打开 Apollo 管理页（仅允许 localhost URL）。
pub fn open_local_url(url: &str) -> Result<(), String> {
    if !is_valid_local_url(url) {
        return Err("仅允许打开本机 localhost 管理页".into());
    }
    let mut cmd = proc_util::new_command("rundll32.exe");
    cmd.args(["url.dll,FileProtocolHandler", url]);
    cmd.spawn().map(|_| ()).map_err(|e| format!("打开浏览器失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SC_QUERY_RUNNING: &str = "\nSERVICE_NAME: ApolloService \n        TYPE               : 10  WIN32_OWN_PROCESS  \n        STATE              : 4  RUNNING \n                                (STOPPABLE, NOT_PAUSABLE, ACCEPTS_PRESHUTDOWN)\n        WIN32_EXIT_CODE    : 0  (0x0)\n";
    const SC_QC: &str = "[SC] QueryServiceConfig 成功\n\nSERVICE_NAME: ApolloService\n        TYPE               : 10  WIN32_OWN_PROCESS \n        START_TYPE         : 3   DEMAND_START\n        ERROR_CONTROL      : 1   NORMAL\n";

    #[test]
    fn privileged_script_must_be_inside_the_app_in_the_expected_layout() {
        let app = tempfile::tempdir().unwrap();
        let scripts = app.path().join("console").join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let action = scripts.join(ACTION_SCRIPT);
        std::fs::create_dir(&action).unwrap();
        assert!(script_in_app(app.path(), ACTION_SCRIPT).is_err());
        std::fs::remove_dir(&action).unwrap();
        assert!(script_in_app(app.path(), ACTION_SCRIPT).is_err());
        std::fs::write(&action, "").unwrap();
        assert_eq!(script_in_app(app.path(), ACTION_SCRIPT).unwrap(), action);
        assert!(script_in_app(app.path(), TASK_SCRIPT).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn privileged_script_rejects_junction_to_sibling_directory() {
        let workspace = tempfile::tempdir().unwrap();
        let app = workspace.path().join("app");
        let outside = workspace.path().join("app-other");
        std::fs::create_dir_all(app.join("console")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join(ACTION_SCRIPT), "").unwrap();
        let junction = app.join("console").join("scripts");
        let result = std::process::Command::new(powershell_exe())
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "New-Item -ItemType Junction -Path $env:SRC_TEST_LINK -Target $env:SRC_TEST_TARGET -ErrorAction Stop | Out-Null"])
            .env("SRC_TEST_LINK", &junction)
            .env("SRC_TEST_TARGET", &outside)
            .status().unwrap();
        assert!(result.success());
        assert!(script_in_app(&app, ACTION_SCRIPT).is_err());
        std::fs::remove_dir(junction).unwrap();
    }

    #[test]
    fn path_prefix_comparison_is_case_insensitive_and_component_wise() {
        assert!(path_starts_with_ci(Path::new(r"C:\Program Files\app\console"), Path::new(r"c:\program files")));
        assert!(!path_starts_with_ci(Path::new(r"C:\Program FilesX\app"), Path::new(r"C:\Program Files")));
        assert!(!path_starts_with_ci(Path::new(r"D:\app"), Path::new(r"C:\Program Files")));
        assert!(path_starts_with_ci(Path::new(r"C:\Program Files"), Path::new(r"C:\Program Files")));
    }

    /// 便携目录（普通用户可写）下的动作脚本一律拒绝提权，即使脚本本身在程序目录内。
    #[test]
    fn portable_directory_never_gets_uac_elevation() {
        let app = tempfile::tempdir().unwrap();
        let scripts = app.path().join("console").join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let action = scripts.join(ACTION_SCRIPT);
        std::fs::write(&action, "").unwrap();
        let err = assert_protected_install_dir(&action).expect_err("便携目录必须拒绝提权");
        assert!(err.contains("受保护"), "{err}");
    }

    /// 部署在受保护目录时不得因为“脚本不在程序目录内”之外的任何原因被拒。
    #[cfg(windows)]
    #[test]
    fn protected_directory_prefix_is_resolvable() {
        let root = program_files_dir().expect("Windows 必须能解析 Program Files");
        assert!(on_fixed_drive(&root), "Program Files 应位于固定磁盘：{}", root.display());
        assert!(path_starts_with_ci(&root, &root));
    }

    #[test]
    fn switching_requires_confirmed_inactive_other_engine() {
        for (action, selected, other) in [
            (LocalAction::StartApollo, SERVICE_APOLLO, SERVICE_OSMIUM),
            (LocalAction::StartOsmium, SERVICE_OSMIUM, SERVICE_APOLLO),
        ] {
            for state in ["unknown", "start_pending", "paused", "stop_pending", "not_found", "stopped"] {
                let services = [(selected, "running"), (SERVICE_TAILSCALE, "running"), (other, state)]
                    .map(|(name, state)| ServiceInfo { name: name.into(), state: state.into(), ..Default::default() });
                assert_eq!(services_match_expectation(action, &services), matches!(state, "not_found" | "stopped"), "{state}");
            }
        }
    }

    #[test]
    fn parses_sc_output() {
        assert_eq!(parse_sc_field(SC_QUERY_RUNNING, "STATE"), Some(4));
        assert_eq!(parse_sc_field(SC_QC, "START_TYPE"), Some(3));
        assert_eq!(start_type_name(3), "manual");
        assert_eq!(state_name(1), "stopped");
        assert_eq!(parse_sc_field("[SC] OpenService 失败 1060:\n", "STATE"), None);
    }

    #[test]
    fn parses_netstat() {
        let out = "\n活动连接\n\n  协议  本地地址          外部地址        状态           PID\n  TCP    0.0.0.0:47984          0.0.0.0:0              LISTENING       42656\n  TCP    0.0.0.0:47990          0.0.0.0:0              LISTENING       42656\n  TCP    192.168.1.50:47989    192.168.1.51:51234    ESTABLISHED     42656\n  TCP    [::]:48010             [::]:0                 LISTENING       42656\n";
        let ports = parse_netstat_listening(out, &STREAM_PORTS);
        let get = |p: u16| ports.iter().find(|x| x.port == p).unwrap().clone();
        assert!(get(47984).listening);
        assert_eq!(get(47984).pid, Some(42656));
        assert!(!get(47989).listening, "ESTABLISHED 不算监听");
        assert!(get(47990).listening);
        assert!(get(48010).listening, "IPv6 [::] 监听");
    }

    #[test]
    fn parses_pnputil_english_and_chinese() {
        let en = "Microsoft PnP Utility\n\nInstance ID:                ROOT\\DISPLAY\\0000\nDevice Description:         GameViewer Virtual Display Adapter\nStatus:                     Started\n\nInstance ID:                ROOT\\DISPLAY\\0001\nDevice Description:         SudoMaker Virtual Display Adapter\nClass Name:                 Display\nStatus:                     Started\nDriver Name:                oem99.inf\n";
        let d = parse_pnputil_device(en, VDA_NAME);
        assert!(d.found && d.ok);
        assert_eq!(d.status, "Started");

        let zh = "Microsoft PnP 工具\r\n\r\n实例 ID:                ROOT\\DISPLAY\\0001\r\n设备描述:         SudoMaker Virtual Display Adapter\r\n状态:                     已禁用\r\n";
        let d = parse_pnputil_device(zh, VDA_NAME);
        assert!(d.found && !d.ok);
        assert_eq!(d.status, "已禁用");

        let none = parse_pnputil_device("Microsoft PnP Utility\n", VDA_NAME);
        assert!(!none.found);
    }

    #[test]
    fn action_whitelist_is_exact() {
        assert_eq!(LocalAction::parse("start"), Some(LocalAction::StartApollo));
        assert_eq!(LocalAction::parse("restart-tailscale"), Some(LocalAction::RestartTailscale));
        for bad in ["START", "start ", "stop; calc", "restart", "", "../start", "start -Action stop"] {
            assert_eq!(LocalAction::parse(bad), None, "{bad:?} 不应被接受");
        }
        for a in LocalAction::ALL {
            assert!(TASK_NAMES.contains(&a.task_name()));
            assert_eq!(LocalAction::parse(a.script_arg()), Some(a));
        }
    }

    fn rec(id: &str, action: &str, status: &str, started: &str) -> LastAction {
        LastAction {
            request_id: id.into(),
            action: action.into(),
            status: status.into(),
            started_at: started.into(),
            started_at_ms: 100,
            ..Default::default()
        }
    }

    #[test]
    fn final_record_detection() {
        let prev = rec("old", "start", "ok", "2026-11-25T10:00:00");
        // 旧记录不算
        assert!(!is_final_record(&prev, Some(&prev), LocalAction::StartApollo, None, 100));
        // 运行中不算
        let running = rec("new", "start", "running", "2026-11-25T10:01:00");
        assert!(!is_final_record(&running, Some(&prev), LocalAction::StartApollo, None, 100));
        // 新的完成记录
        let done = rec("new", "start", "ok", "2026-11-25T10:01:00");
        assert!(is_final_record(&done, Some(&prev), LocalAction::StartApollo, None, 100));
        assert!(!is_final_record(&done, None, LocalAction::StartApollo, None, 101));
        // 动作不匹配
        assert!(!is_final_record(&done, Some(&prev), LocalAction::Stop, None, 100));
        // UAC 路径必须匹配请求 ID
        assert!(!is_final_record(&done, None, LocalAction::StartApollo, Some("other"), 100));
        assert!(is_final_record(&done, None, LocalAction::StartApollo, Some("new"), 100));
    }

    #[test]
    fn last_action_json_with_bom() {
        let dir = std::env::temp_dir().join(format!("rsc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("last-action.json");
        let json = "\u{feff}{\"requestId\":\"ps-1\",\"action\":\"stop\",\"status\":\"ok\",\"exitCode\":0,\"message\":\"[ApolloService] 已停止。\",\"startedAt\":\"a\",\"finishedAt\":\"b\",\"services\":{}}";
        std::fs::write(&p, json.as_bytes()).unwrap();
        let r = read_last_action(&p).expect("parse");
        assert_eq!(r.action, "stop");
        assert_eq!(r.exit_code, Some(0));
        assert!(r.message.contains("已停止"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_restart_receipt_is_unconfirmed_even_when_running() {
        let services = vec![ServiceInfo { name: SERVICE_TAILSCALE.into(), state: "running".into(), ..Default::default() }];
        let result = finish_action(LocalAction::RestartTailscale, "task".into(), "req".into(), String::new(), None, services, 18_000);
        assert!(!result.ok);
        assert_eq!(result.status, "timeout");
        assert!(result.message.contains("待确认"));
    }

    #[test]
    fn receipt_and_service_state_decide_outcome() {
        let svc = |state: &str| vec![ServiceInfo { name: SERVICE_TAILSCALE.into(), state: state.into(), ..Default::default() }];
        let finish = |status: &str, state: &str| {
            let receipt = rec("new", "restart-tailscale", status, "t");
            finish_action(LocalAction::RestartTailscale, "task".into(), String::new(), String::new(), Some(receipt), svc(state), 1)
        };
        let done = finish("ok", "running");
        assert!(done.ok);
        assert_eq!(done.request_id, "new");
        for (status, state) in [("error", "running"), ("ok", "stopped"), ("ok", "unknown")] {
            let r = finish(status, state);
            assert!(!r.ok && r.status == "error", "回执 {status} + 服务 {state} 不能算成功");
        }
    }

    #[test]
    fn port_query_failure_is_not_reported_as_checked() {
        let line = "  TCP    0.0.0.0:47984    0.0.0.0:0    LISTENING    42\n";
        let ok = CmdOutput { status: Some(0), stdout: line.into(), ..Default::default() };
        let (ports, checked) = ports_from_output(Some(&ok));
        assert!(checked && ports[0].listening);
        assert_eq!(ports.len(), STREAM_PORTS.len());
        assert!(!ports_from_output(None).1);
        assert!(!ports_from_output(Some(&CmdOutput { status: Some(1), ..ok.clone() })).1);
        assert!(!ports_from_output(Some(&CmdOutput { timed_out: true, ..ok.clone() })).1);
        assert!(!ports_from_output(Some(&CmdOutput { truncated: true, ..ok })).1);
    }

    #[test]
    fn task_lookup_needs_explicit_absence_for_uninstall() {
        let mut out = CmdOutput { status: Some(0), ..Default::default() };
        assert_eq!(task_registration(Some(&out)), Some(true));
        out.status = Some(1);
        out.stderr = "ERROR: The system cannot find the file specified.".into();
        assert_eq!(task_registration(Some(&out)), Some(false));
        out.stderr = "错误: 系统找不到指定的文件。\n".into();
        assert_eq!(task_registration(Some(&out)), Some(false));
        out.timed_out = true;
        assert_eq!(task_registration(Some(&out)), None);
        out.timed_out = false;
        out.stderr = "ERROR: Access is denied.".into();
        assert_eq!(task_registration(Some(&out)), None);
        assert_eq!(task_registration(None), None);
        let tasks: Vec<_> = TASK_NAMES.iter().map(|name| TaskInfo {
            name: name.to_string(), action: String::new(), registered: None,
        }).collect();
        assert!(!tasks_match(&tasks, false));
        assert!(!tasks_match(&[], false));
        let with = |states: [Option<bool>; 4]| -> Vec<TaskInfo> {
            tasks.iter().cloned().zip(states).map(|(t, registered)| TaskInfo { registered, ..t }).collect()
        };
        assert!(tasks_match(&with([Some(false); 4]), false), "全部明确不存在才算卸载成功");
        assert!(!tasks_match(&with([Some(false), None, Some(false), Some(false)]), false));
        assert!(!tasks_match(&with([Some(true), None, Some(true), Some(true)]), true));
    }

    #[test]
    fn expectation_check() {
        let svc = |name: &str, state: &str| ServiceInfo { name: name.into(), state: state.into(), ..Default::default() };
        let running = vec![svc(SERVICE_APOLLO, "running"), svc(SERVICE_TAILSCALE, "running"), svc(SERVICE_OSMIUM, "stopped")];
        let osmium = vec![svc(SERVICE_APOLLO, "stopped"), svc(SERVICE_TAILSCALE, "running"), svc(SERVICE_OSMIUM, "running")];
        let both = vec![svc(SERVICE_APOLLO, "running"), svc(SERVICE_TAILSCALE, "running"), svc(SERVICE_OSMIUM, "running")];
        assert!(services_match_expectation(LocalAction::StartOsmium, &osmium));
        assert!(!services_match_expectation(LocalAction::StartApollo, &both));
        assert!(!services_match_expectation(LocalAction::StartOsmium, &both));
        let stopped = vec![svc(SERVICE_APOLLO, "stopped"), svc(SERVICE_TAILSCALE, "stopped"), svc(SERVICE_OSMIUM, "stopped")];
        assert!(services_match_expectation(LocalAction::StartApollo, &running));
        assert!(!services_match_expectation(LocalAction::StartApollo, &stopped));
        assert!(services_match_expectation(LocalAction::Stop, &stopped));
        assert!(services_match_expectation(LocalAction::RestartTailscale, &running));
        let mixed = vec![svc(SERVICE_APOLLO, "stopped"), svc(SERVICE_TAILSCALE, "running")];
        assert!(services_match_expectation(LocalAction::RestartTailscale, &mixed));
        assert!(!services_match_expectation(LocalAction::Stop, &mixed));
    }
}
