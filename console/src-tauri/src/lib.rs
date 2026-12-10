//! 远程串流控制台 · Tauri v2 后端入口：命令注册、单实例、系统托盘与关闭到托盘。

pub mod aliyun_ssh;
pub mod apollo_log;
pub mod clipboard;
pub mod config_store;
pub mod diagnostics;
pub mod local_services;
pub mod osmium_log;
pub mod preflight;
pub mod proc_util;
pub mod tailscale_monitor;
mod tray;
mod wallpaper;

use aliyun_ssh::{AliyunActionResult, AliyunInspect, AliyunOp};
use apollo_log::ApolloLogReport;
use config_store::{ConsoleConfig, LoadedConfig};
use local_services::{ActionOutcome, LocalAction, LocalStatus, TaskOpResult};
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;
use tailscale_monitor::{PingReport, RateTracker, RealtimeSample, TailscaleStatus};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

pub const EVENT_ACTION_STARTED: &str = "console://action-started";
pub const EVENT_ACTION_RESULT: &str = "console://action-result";
pub const EVENT_VISIBILITY: &str = "console://visibility";

/// 全局状态。
pub struct AppState {
    pub loaded: RwLock<LoadedConfig>,
    pub local_busy: AtomicBool,
    pub aliyun_busy: AtomicBool,
    pub preflight_busy: AtomicBool,
    pub rate: Mutex<RateTracker>,
    pub last_aliyun: Mutex<Option<AliyunInspect>>,
}

impl AppState {
    pub fn config(&self) -> ConsoleConfig {
        self.loaded.read().unwrap_or_else(|e| e.into_inner()).config.clone()
    }
}

/// RAII 忙碌标记：离开作用域自动释放，防止重复点击并发执行。
struct BusyGuard<'a>(&'a AtomicBool);
impl<'a> BusyGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| BusyGuard(flag))
    }
}
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn join_err(e: impl std::fmt::Display) -> String {
    format!("后台任务异常：{e}")
}

// ------------------------------------------------------------------ 应用信息

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub active_engine: String,
    pub config_path: String,
    pub config_created: bool,
    pub config_warnings: Vec<String>,
    pub console_root: String,
    pub aliyun_host: String,
    pub relay_port: u16,
    pub relay_endpoint: String,
    pub apollo_web_url: String,
    pub apollo_log_path: String,
    pub ssh_key_present: bool,
    pub relay_node_name: String,
    pub known_peers: Vec<String>,
}

#[tauri::command]
fn get_app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    let loaded = state.loaded.read().unwrap_or_else(|e| e.into_inner());
    let cfg = &loaded.config;
    AppInfo {
        version: app.package_info().version.to_string(),
        active_engine: cfg.active_engine.clone(),
        config_path: loaded.source_path.clone(),
        config_created: loaded.created_default,
        config_warnings: loaded.warnings.clone(),
        console_root: cfg.console_root.clone(),
        aliyun_host: cfg.aliyun_host.clone(),
        relay_port: cfg.relay_port,
        relay_endpoint: cfg.relay_endpoint(),
        apollo_web_url: cfg.apollo_web_url.clone(),
        apollo_log_path: cfg.apollo_log_path.clone(),
        // 只检查文件是否存在，绝不读取私钥内容
        ssh_key_present: !cfg.ssh_key_path.trim().is_empty() && Path::new(&cfg.ssh_key_path).is_file(),
        relay_node_name: cfg.relay_node_name.clone(),
        known_peers: cfg.known_peers.clone(),
    }
}

#[tauri::command]
fn set_active_engine(app: AppHandle, state: State<'_, AppState>, engine: String) -> Result<String, String> {
    if !config_store::valid_engine(&engine) {
        return Err("引擎必须为 osmium 或 apollo".into());
    }
    let mut loaded = state.loaded.write().unwrap_or_else(|e| e.into_inner());
    if loaded.config.active_engine != engine {
        let mut next = loaded.clone();
        next.config.active_engine.clone_from(&engine);
        config_store::save_config(&next)?;
        *loaded = next;
    }
    drop(loaded);
    tray::update_start_label(&app, &engine).map_err(join_err)?;
    Ok(engine)
}

// ------------------------------------------------------------------ 本机服务

#[tauri::command]
async fn get_local_status(state: State<'_, AppState>) -> Result<LocalStatus, String> {
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || local_services::query_status(&cfg))
        .await
        .map_err(join_err)
}

/// 执行本机白名单动作的公共实现（前端按钮与托盘菜单共用）。
pub async fn perform_local_action(app: AppHandle, action: LocalAction, source: &str) -> ActionOutcome {
    let state = app.state::<AppState>();
    let Some(_guard) = BusyGuard::acquire(&state.local_busy) else {
        return ActionOutcome {
            ok: false,
            action: action.script_arg().into(),
            label: action.label_zh().into(),
            via: String::new(),
            status: "busy".into(),
            exit_code: None,
            message: "已有本机服务或计划任务操作正在执行，请等待其完成。".into(),
            elapsed_ms: 0,
            services: Vec::new(),
            request_id: String::new(),
        };
    };
    let _ = app.emit(
        EVENT_ACTION_STARTED,
        serde_json::json!({ "action": action.script_arg(), "label": action.label_zh(), "source": source }),
    );
    let outcome = tauri::async_runtime::spawn_blocking(move || local_services::run_action(action))
        .await
        .unwrap_or_else(|e| ActionOutcome {
            ok: false,
            action: action.script_arg().into(),
            label: action.label_zh().into(),
            via: String::new(),
            status: "failed".into(),
            exit_code: None,
            message: join_err(e),
            elapsed_ms: 0,
            services: Vec::new(),
            request_id: String::new(),
        });
    if matches!(action, LocalAction::Stop | LocalAction::RestartTailscale) {
        if let Ok(mut r) = state.rate.lock() {
            r.reset();
        }
    }
    let _ = app.emit(EVENT_ACTION_RESULT, &outcome);
    tray::update_tooltip(&app, &outcome);
    outcome
}

#[tauri::command]
async fn run_local_action(app: AppHandle, action: String) -> Result<ActionOutcome, String> {
    let action = LocalAction::parse(&action).ok_or_else(|| "不在白名单内的动作".to_string())?;
    Ok(perform_local_action(app, action, "window").await)
}

async fn task_script(state: State<'_, AppState>, install: bool) -> Result<TaskOpResult, String> {
    let Some(_guard) = BusyGuard::acquire(&state.local_busy) else {
        return Err("本机服务或计划任务操作正在执行".into());
    };
    tauri::async_runtime::spawn_blocking(move || local_services::run_task_script(install))
        .await
        .map_err(join_err)
}

#[tauri::command]
async fn install_tasks(state: State<'_, AppState>) -> Result<TaskOpResult, String> {
    task_script(state, true).await
}

#[tauri::command]
async fn uninstall_tasks(state: State<'_, AppState>) -> Result<TaskOpResult, String> {
    task_script(state, false).await
}

#[tauri::command]
fn open_apollo_web(state: State<'_, AppState>) -> Result<(), String> {
    local_services::open_local_url(&state.config().apollo_web_url)
}

// ------------------------------------------------------------------ Tailscale

#[tauri::command]
async fn get_tailscale_status(state: State<'_, AppState>) -> Result<TailscaleStatus, String> {
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || tailscale_monitor::query_status(&cfg))
        .await
        .map_err(join_err)
}

#[tauri::command]
async fn tailscale_ping(state: State<'_, AppState>, target: String) -> Result<PingReport, String> {
    if !tailscale_monitor::is_valid_ping_target(&target) {
        return Err("目标地址非法".into());
    }
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || tailscale_monitor::tailscale_ping(&cfg, &target))
        .await
        .map_err(join_err)
}

#[tauri::command]
async fn icmp_ping(ip: String) -> Result<Option<f64>, String> {
    tauri::async_runtime::spawn_blocking(move || tailscale_monitor::icmp_ping(&ip))
        .await
        .map_err(join_err)?
}

/// 实时采样：一次 `tailscale status` 计算收发速率 + 可选 ICMP 延迟（并行执行）。
#[tauri::command]
async fn sample_realtime(state: State<'_, AppState>, ping_target: Option<String>) -> Result<RealtimeSample, String> {
    let cfg = state.config();
    let ping_task = ping_target
        .filter(|t| !t.trim().is_empty())
        .map(|ip| tauri::async_runtime::spawn_blocking(move || tailscale_monitor::icmp_ping(&ip).ok().flatten()));
    let status = tauri::async_runtime::spawn_blocking(move || tailscale_monitor::query_status(&cfg))
        .await
        .map_err(join_err)?;
    let latency_ms = match ping_task {
        Some(h) => h.await.ok().flatten(),
        None => None,
    };
    let running = status.available && status.backend_state == "Running";
    let (tx, rx) = if running {
        let mut tracker = state.rate.lock().map_err(|_| "速率状态锁异常".to_string())?;
        match tracker.update(Instant::now(), status.total_tx_bytes, status.total_rx_bytes) {
            Some((tx, rx)) => (Some(tx), Some(rx)),
            None => (None, None),
        }
    } else {
        if let Ok(mut t) = state.rate.lock() {
            t.reset();
        }
        (None, None)
    };
    Ok(RealtimeSample {
        ts_ms: proc_util::now_ms(),
        tailscale_running: running,
        tx_mbps: tx,
        rx_mbps: rx,
        latency_ms,
        active_peers: status.peers.iter().filter(|p| p.active).count() as u32,
    })
}

// ------------------------------------------------------------------ 出门前链路自检

/// 一键链路自检：服务 → 端口 → Tailscale 登录 → 目标在线 → tailscale ping。
#[tauri::command]
async fn run_preflight_check(state: State<'_, AppState>, target: Option<String>) -> Result<preflight::PreflightReport, String> {
    let target = target.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if let Some(t) = target.as_deref() {
        if !tailscale_monitor::is_valid_ping_target(t) {
            return Err("目标设备名或地址非法".into());
        }
    }
    let Some(_guard) = BusyGuard::acquire(&state.preflight_busy) else {
        return Err("链路自检正在进行中，请稍候".into());
    };
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || preflight::run_preflight(&cfg, target.as_deref()))
        .await
        .map_err(join_err)
}

// ------------------------------------------------------------------ Apollo 日志

#[tauri::command]
async fn get_apollo_log(state: State<'_, AppState>) -> Result<ApolloLogReport, String> {
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || {
        apollo_log::read_report_cached(Path::new(&cfg.apollo_log_path), apollo_log::DEFAULT_MAX_LINES)
    })
    .await
    .map_err(join_err)
}

#[tauri::command]
async fn get_osmium_log(
    state: State<'_, AppState>, max_lines: Option<usize>, include_raw: Option<bool>, service_only: Option<bool>,
) -> Result<osmium_log::OsmiumLogReport, String> {
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || {
        if service_only.unwrap_or(false) {
            return osmium_log::read_service_report(&cfg);
        }
        osmium_log::read_report(&cfg, max_lines.unwrap_or(osmium_log::DEFAULT_MAX_LINES), include_raw.unwrap_or(false))
    }).await.map_err(join_err)
}

// ------------------------------------------------------------------ 阿里云

fn find_relay_peer(ts: &TailscaleStatus, host: &str) -> Option<(bool, String)> {
    ts.peers
        .iter()
        .find(|p| p.is_relay_node)
        .or_else(|| ts.peers.iter().find(|p| p.cur_addr.starts_with(host)))
        .map(|p| (p.online, p.path.label.clone()))
}

#[tauri::command]
async fn aliyun_inspect(state: State<'_, AppState>) -> Result<AliyunInspect, String> {
    let cfg = state.config();
    let cfg_ssh = cfg.clone();
    let cfg_ts = cfg.clone();
    let ssh = tauri::async_runtime::spawn_blocking(move || aliyun_ssh::run_inspect(&cfg_ssh));
    let ts = tauri::async_runtime::spawn_blocking(move || tailscale_monitor::query_status(&cfg_ts));
    let health = aliyun_ssh::check_relay_health(&cfg.aliyun_host).await;
    let mut result = ssh.await.map_err(join_err)?;
    result.health = health;
    if let Ok(ts) = ts.await {
        if let Some((online, label)) = find_relay_peer(&ts, &cfg.aliyun_host) {
            result.tailnet_online = Some(online);
            result.tailnet_path = label;
        }
    }
    if let Ok(mut last) = state.last_aliyun.lock() {
        *last = Some(result.clone());
    }
    Ok(result)
}

#[tauri::command]
async fn aliyun_action(state: State<'_, AppState>, op: AliyunOp) -> Result<AliyunActionResult, String> {
    if !op.is_mutating() {
        return Err("Inspect 请调用 aliyun_inspect".into());
    }
    let Some(_guard) = BusyGuard::acquire(&state.aliyun_busy) else {
        return Err("已有阿里云操作正在执行，请稍候".into());
    };
    let cfg = state.config();
    tauri::async_runtime::spawn_blocking(move || aliyun_ssh::run_op(&cfg, op))
        .await
        .map_err(join_err)
}

// ------------------------------------------------------------------ 诊断摘要

/// 生成脱敏诊断摘要并直接写入系统剪贴板（Win32），返回摘要文本供前端预览。
#[tauri::command]
async fn copy_diagnostic_summary(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let text = get_diagnostic_summary(app, state).await?;
    let copy = text.clone();
    tauri::async_runtime::spawn_blocking(move || clipboard::set_text(&copy))
        .await
        .map_err(join_err)??;
    Ok(text)
}

#[tauri::command]
async fn get_diagnostic_summary(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    let cfg = state.config();
    let last_aliyun = state.last_aliyun.lock().ok().and_then(|g| g.clone());
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let local = local_services::query_status(&cfg);
        let ts = tailscale_monitor::query_status(&cfg);
        let log = if cfg.active_engine == "osmium" {
            diagnostics::EngineLog::Osmium(osmium_log::read_report(&cfg, 1, false))
        } else {
            diagnostics::EngineLog::Apollo(apollo_log::read_report_cached(
                Path::new(&cfg.apollo_log_path), apollo_log::DEFAULT_MAX_LINES))
        };
        diagnostics::build_summary(
            &version,
            &cfg.relay_endpoint(),
            &cfg.aliyun_host,
            &local,
            &ts,
            &log,
            last_aliyun.as_ref(),
        )
    })
    .await
    .map_err(join_err)
}

// ------------------------------------------------------------------ 窗口控制

pub fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = app.emit(EVENT_VISIBILITY, true);
    }
}

pub fn run() {
    let loaded = config_store::load();
    tauri::Builder::default()
        // 单实例必须最先注册：重复启动时激活已有窗口
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_main_window(app);
        }))
        .manage(AppState {
            loaded: RwLock::new(loaded),
            local_busy: AtomicBool::new(false),
            aliyun_busy: AtomicBool::new(false),
            preflight_busy: AtomicBool::new(false),
            rate: Mutex::new(RateTracker::default()),
            last_aliyun: Mutex::new(None),
        })
        .setup(|app| {
            tray::create_tray(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    // 关闭按钮只隐藏到托盘；退出仅由托盘“退出控制台”触发，且不停止 Apollo/Tailscale
                    api.prevent_close();
                    let _ = window.hide();
                    let _ = window.app_handle().emit(EVENT_VISIBILITY, false);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            wallpaper::get_desktop_wallpaper,
            get_app_info,
            set_active_engine,
            get_local_status,
            run_local_action,
            install_tasks,
            uninstall_tasks,
            open_apollo_web,
            get_tailscale_status,
            tailscale_ping,
            icmp_ping,
            sample_realtime,
            run_preflight_check,
            get_apollo_log,
            get_osmium_log,
            aliyun_inspect,
            aliyun_action,
            get_diagnostic_summary,
            copy_diagnostic_summary
        ])
        .run(tauri::generate_context!())
        .expect("远程串流控制台启动失败");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_guard_is_exclusive_and_released_on_drop() {
        let flag = AtomicBool::new(false);
        let first = BusyGuard::acquire(&flag).expect("首次获取");
        assert!(BusyGuard::acquire(&flag).is_none(), "占用期间不得再次获取");
        drop(first);
        assert!(BusyGuard::acquire(&flag).is_some(), "释放后可再次获取");
    }
}
