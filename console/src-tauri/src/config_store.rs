//! 非敏感配置 `config.json` 的定位、加载、校验与默认回写。
//!
//! 配置写入当前用户的 AppData，旧版相对路径仅用于读取和迁移。
//! 配置中只允许出现路径与连接参数，绝不保存密码、私钥内容等敏感信息。

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// 无法定位可执行文件目录时使用的回退相对路径（相对当前工作目录）。
pub const DEFAULT_CONSOLE_ROOT: &str = "./console";
pub const DEFAULT_CONFIG_PATH: &str = "./console/config.json";

pub fn default_console_root(exe_dir: Option<&Path>) -> PathBuf {
    exe_dir
        .map(|dir| dir.join("console"))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONSOLE_ROOT))
}

fn absolute_dir(value: Option<OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

fn config_target(override_dir: Option<OsString>, appdata: Option<OsString>) -> Option<PathBuf> {
    absolute_dir(override_dir)
        .or_else(|| absolute_dir(appdata).map(|dir| dir.join("stream-relay-console")))
        .map(|dir| dir.join("config.json"))
}

pub fn last_action_file() -> Option<PathBuf> {
    absolute_dir(std::env::var_os("LOCALAPPDATA"))
        .map(|dir| dir.join("stream-relay-console").join("last-action.json"))
}

pub const OSMIUM_PROFILE: &str = r"C:\ProgramData\Osmium\ServiceProfile";

pub fn valid_engine(engine: &str) -> bool {
    matches!(engine, "osmium" | "apollo")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ConsoleConfig {
    pub aliyun_host: String,
    pub aliyun_user: String,
    pub ssh_key_path: String,
    pub tailscale_cli: String,
    pub apollo_log_path: String,
    pub apollo_web_url: String,
    pub active_engine: String,
    pub osmium_service_log_dir: String,
    pub osmium_ui_log_dir: String,
    pub osmium_install_dir: String,
    pub relay_port: u16,
    pub console_root: String,
    /// 本机 Tailscale 公网端点命中这些前缀即视为运营商直连。
    pub domestic_endpoint_prefixes: Vec<String>,
    /// Tailnet 中承担 Peer Relay 角色的节点名（短名或主机名）；留空则不标记任何节点。
    #[serde(default)]
    pub relay_node_name: String,
    /// 需要在设备列表中固定展示的节点名；留空则只展示实际发现的节点。
    #[serde(default)]
    pub known_peers: Vec<String>,
}

impl Default for ConsoleConfig {
    fn default() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
        Self {
            aliyun_host: "relay.example.com".into(),
            aliyun_user: "ubuntu".into(),
            ssh_key_path: String::new(),
            tailscale_cli: r"C:\Program Files\Tailscale\tailscale.exe".into(),
            apollo_log_path: r"C:\Program Files\Apollo\config\sunshine.log".into(),
            apollo_web_url: "https://localhost:47990".into(),
            active_engine: "osmium".into(),
            osmium_service_log_dir: format!(r"{OSMIUM_PROFILE}\logs"),
            osmium_ui_log_dir: String::new(),
            osmium_install_dir: String::new(),
            relay_port: 40000,
            console_root: default_console_root(exe_dir.as_deref()).display().to_string(),
            domestic_endpoint_prefixes: Vec::new(),
            relay_node_name: String::new(),
            known_peers: Vec::new(),
        }
    }
}

static HOSTNAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$")
        .expect("hostname regex")
});
static USER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z_][a-z0-9_-]{0,31}$").expect("user regex"));
static LOCAL_URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https?://(localhost|127\.0\.0\.1)(:\d{1,5})?(/[A-Za-z0-9._~/#?&=%-]*)?$").expect("url regex")
});
static PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9A-Fa-f.:]{1,40}$").expect("prefix regex"));

/// 校验主机名或 IP（不允许以 `-` 开头，防止被当作命令行选项）。
pub fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || host.starts_with('-') {
        return false;
    }
    host.parse::<IpAddr>().is_ok() || HOSTNAME_RE.is_match(host)
}

pub fn is_valid_user(user: &str) -> bool {
    USER_RE.is_match(user)
}

/// 仅允许打开本机管理页 URL，杜绝把任意 URL / 命令交给系统外壳。
pub fn is_valid_local_url(url: &str) -> bool {
    LOCAL_URL_RE.is_match(url)
}

/// Windows 路径基本安全校验：非空、无引号/控制字符/换行，长度合理。
pub fn is_safe_path(p: &str) -> bool {
    !p.trim().is_empty()
        && p.len() < 400
        && !p.chars().any(|c| c.is_control() || c == '"' || c == '\'' || c == '`' || c == '|' || c == '<' || c == '>')
}

impl ConsoleConfig {
    /// 校验并就地修复：非法字段回退为默认值，返回告警列表（空表示全部合法）。
    pub fn validate_and_fix(&mut self) -> Vec<String> {
        let def = ConsoleConfig::default();
        let mut warnings = Vec::new();

        if !is_valid_host(&self.aliyun_host) {
            warnings.push(format!("aliyunHost 非法（{}），已回退为 {}", self.aliyun_host, def.aliyun_host));
            self.aliyun_host = def.aliyun_host.clone();
        }
        if !is_valid_user(&self.aliyun_user) {
            warnings.push(format!("aliyunUser 非法，已回退为 {}", def.aliyun_user));
            self.aliyun_user = def.aliyun_user.clone();
        }
        if self.relay_port == 0 {
            warnings.push(format!("relayPort 非法，已回退为 {}", def.relay_port));
            self.relay_port = def.relay_port;
        }
        if !valid_engine(&self.active_engine) {
            warnings.push("activeEngine 非法，已回退为 osmium".into());
            self.active_engine = def.active_engine.clone();
        }
        if !self.osmium_ui_log_dir.is_empty() && !is_safe_path(&self.osmium_ui_log_dir) {
            warnings.push("osmiumUiLogDir 非法，已使用默认日志目录".into());
            self.osmium_ui_log_dir.clear();
        }
        for (name, value, default) in [
            ("tailscaleCli", &mut self.tailscale_cli, &def.tailscale_cli),
            ("apolloLogPath", &mut self.apollo_log_path, &def.apollo_log_path),
            ("osmiumServiceLogDir", &mut self.osmium_service_log_dir, &def.osmium_service_log_dir),
            ("consoleRoot", &mut self.console_root, &def.console_root),
        ] {
            if !is_safe_path(value) {
                warnings.push(format!("{name} 含非法字符或为空，已回退为默认值"));
                *value = default.clone();
            }
        }
        if !self.osmium_install_dir.is_empty() && !is_safe_path(&self.osmium_install_dir) {
            warnings.push("osmiumInstallDir 含非法字符，已清空".into());
            self.osmium_install_dir.clear();
        }
        // sshKeyPath 允许留空：留空时所有 SSH 操作直接报错提示填写，不会尝试连接
        if !self.ssh_key_path.is_empty() && !is_safe_path(&self.ssh_key_path) {
            warnings.push("sshKeyPath 含非法字符，已清空".into());
            self.ssh_key_path.clear();
        }
        if !is_valid_local_url(&self.apollo_web_url) {
            warnings.push(format!(
                "apolloWebUrl 只允许 localhost / 127.0.0.1 地址，已回退为 {}",
                def.apollo_web_url
            ));
            self.apollo_web_url = def.apollo_web_url.clone();
        }
        let before = self.domestic_endpoint_prefixes.len();
        self.domestic_endpoint_prefixes.retain(|p| PREFIX_RE.is_match(p));
        if self.domestic_endpoint_prefixes.len() != before {
            warnings.push("domesticEndpointPrefixes 中存在非法前缀，已忽略".into());
        }
        if !self.relay_node_name.is_empty()
            && (self.relay_node_name.len() > 64 || self.relay_node_name.chars().any(char::is_control))
        {
            warnings.push("relayNodeName 含非法字符或过长，已清空".into());
            self.relay_node_name.clear();
        }
        let peers_before = self.known_peers.len();
        self.known_peers.retain(|p| is_valid_host(p));
        if self.known_peers.len() != peers_before {
            warnings.push("knownPeers 中存在非法节点名，已忽略".into());
        }
        warnings
    }

    /// 中继静态端点，例如 `relay.example.com:40000`。
    pub fn relay_endpoint(&self) -> String {
        format!("{}:{}", self.aliyun_host, self.relay_port)
    }
}

/// 加载结果（含来源路径与告警，供前端“关于/诊断”展示）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedConfig {
    pub config: ConsoleConfig,
    pub source_path: String,
    pub created_default: bool,
    pub warnings: Vec<String>,
    #[serde(skip)]
    writable_path: Option<PathBuf>,
}

/// 在原配置目录写临时文件，再原子替换源文件。
pub fn save_config(loaded: &LoadedConfig) -> Result<(), String> {
    let target = loaded.writable_path.as_deref().ok_or("没有可写回的用户配置")?;
    let text = std::fs::read_to_string(target).map_err(|e| format!("读取配置失败：{e}"))?;
    let mut fields: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("配置解析失败：{e}"))?;
    fields.insert("activeEngine".into(), loaded.config.active_engine.clone().into());
    write_config(target, &fields, true)
}

fn write_config(target: &Path, config: &impl Serialize, replace: bool) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut temp, config)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        if replace {
            temp.persist(target)?;
        } else {
            temp.persist_noclobber(target)?;
        }
        Ok(())
    };
    write().map_err(|e| format!("写入 {} 失败：{e}", target.display()))
}

/// 生成按优先级排列的候选路径。
fn legacy_paths(exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match exe_dir {
        Some(dir) => {
            out.push(dir.join("config.json"));
            out.push(dir.join("console").join("config.json"));
            if let Some(parent) = dir.parent() {
                out.push(parent.join("console").join("config.json"));
            }
        }
        None => out.push(PathBuf::from(DEFAULT_CONFIG_PATH)),
    }
    out
}

/// 解析配置文本（容忍 UTF-8 BOM），并做字段校验修复。
pub fn parse_config(text: &str) -> Result<(ConsoleConfig, Vec<String>), String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut cfg: ConsoleConfig =
        serde_json::from_str(text).map_err(|e| format!("config.json 解析失败：{e}"))?;
    let warnings = cfg.validate_and_fix();
    Ok((cfg, warnings))
}

/// 用户配置优先。旧文件只读，首次迁移保留原字段并使用无覆盖写入。
fn load_from(target: Option<&Path>, legacy: &[PathBuf]) -> LoadedConfig {
    let mut warnings = Vec::new();
    let mut target_missing = target.is_some();
    for path in target.into_iter().chain(legacy.iter().map(PathBuf::as_path)) {
        let is_target = Some(path) == target;
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                target_missing &= !is_target;
                warnings.push(format!("读取 {} 失败：{e}", path.display()));
                continue;
            }
        };
        target_missing &= !is_target;
        let (config, field_warnings) = match parse_config(&text) {
            Ok(parsed) => parsed,
            Err(e) => {
                warnings.push(format!("{}：{e}", path.display()));
                continue;
            }
        };
        warnings.extend(field_warnings);
        let mut writable_path = is_target.then(|| path.to_owned());
        if let Some(target) = target.filter(|_| target_missing) {
            let fields: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .expect("已验证 JSON");
            match write_config(target, &fields, false) {
                Ok(()) => writable_path = Some(target.to_owned()),
                Err(e) => warnings.push(format!("旧配置迁移失败，将以只读方式使用：{e}")),
            }
        }
        let source = writable_path.as_deref().unwrap_or(path);
        return LoadedConfig {
            config,
            source_path: source.display().to_string(),
            created_default: false,
            warnings,
            writable_path,
        };
    }

    let config = ConsoleConfig::default();
    let writable_path = target.filter(|_| target_missing).and_then(|target| {
        match write_config(target, &config, false) {
            Ok(()) => Some(target.to_owned()),
            Err(e) => {
                warnings.push(e);
                None
            }
        }
    });
    if writable_path.is_none() {
        warnings.push("无法写入用户配置，已使用内置默认值".into());
    }
    LoadedConfig {
        config,
        source_path: writable_path.as_ref().map_or_else(|| "<内置默认>".into(), |p| p.display().to_string()),
        created_default: true,
        warnings,
        writable_path,
    }
}

pub fn load() -> LoadedConfig {
    let exe = std::env::current_exe().ok();
    let target = config_target(
        std::env::var_os("STREAM_RELAY_CONFIG_DIR"),
        std::env::var_os("APPDATA"),
    );
    let mut loaded = load_from(target.as_deref(), &legacy_paths(exe.as_deref().and_then(Path::parent)));
    if std::env::var_os("STREAM_RELAY_CONFIG_DIR").is_some_and(|p| !Path::new(&p).is_absolute()) {
        loaded.warnings.push("STREAM_RELAY_CONFIG_DIR 必须为绝对路径，已忽略".into());
    }
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let mut cfg = ConsoleConfig::default();
        assert!(cfg.validate_and_fix().is_empty());
        assert_eq!(cfg.relay_endpoint(), "relay.example.com:40000");
        assert_eq!(cfg.aliyun_user, "ubuntu");
        assert!(cfg.ssh_key_path.is_empty(), "默认不携带任何私钥路径");
        assert!(cfg.domestic_endpoint_prefixes.is_empty());
        assert!(cfg.osmium_install_dir.is_empty());
    }

    #[test]
    fn parse_spec_config_with_bom() {
        let text = "\u{feff}{\"aliyunHost\":\"relay.example.com\",\"aliyunUser\":\"ubuntu\",\"relayPort\":40000,\
                    \"consoleRoot\":\"C:\\\\app\\\\console\"}";
        let (cfg, warnings) = parse_config(text).expect("parse");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg.aliyun_user, "ubuntu");
        // 缺失字段使用默认值
        assert_eq!(cfg.apollo_web_url, "https://localhost:47990");
    }

    #[test]
    fn new_fields_default_when_absent() {
        // 旧配置缺少新字段时反序列化成功且保持空值
        let (cfg, warnings) = parse_config(r#"{"aliyunHost":"relay.example.com"}"#).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.relay_node_name.is_empty());
        assert!(cfg.known_peers.is_empty());
        // 留空的 sshKeyPath 是合法状态，不产生告警
        let (cfg, warnings) = parse_config(r#"{"sshKeyPath":""}"#).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.ssh_key_path.is_empty());
    }

    #[test]
    fn new_fields_are_validated() {
        let (cfg, warnings) = parse_config(
            r#"{"knownPeers":["phone","tablet-client","bad name;"],"relayNodeName":"relay-node"}"#,
        )
        .unwrap();
        assert_eq!(cfg.known_peers, vec!["phone".to_string(), "tablet-client".to_string()]);
        assert_eq!(cfg.relay_node_name, "relay-node");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn rejects_injection_and_falls_back() {
        let text = r#"{
            "aliyunHost": "203.0.113.20; rm -rf /",
            "aliyunUser": "root && curl x",
            "apolloWebUrl": "https://evil.example.com/",
            "relayPort": 0,
            "consoleRoot": "D:\\x\" & calc.exe",
            "sshKeyPath": "C:\\key\" & calc.exe",
            "domesticEndpointPrefixes": ["198.51.", "$(whoami)"]
        }"#;
        let (cfg, warnings) = parse_config(text).expect("parse");
        let def = ConsoleConfig::default();
        assert_eq!(cfg.aliyun_host, def.aliyun_host);
        assert_eq!(cfg.aliyun_user, def.aliyun_user);
        assert_eq!(cfg.apollo_web_url, "https://localhost:47990");
        assert_eq!(cfg.relay_port, 40000);
        assert_eq!(cfg.console_root, def.console_root);
        assert!(cfg.ssh_key_path.is_empty(), "非法密钥路径必须清空而不是回退到某个默认值");
        assert_eq!(cfg.domestic_endpoint_prefixes, vec!["198.51.".to_string()]);
        assert!(warnings.len() >= 5, "{warnings:?}");
    }

    #[test]
    fn host_validation() {
        assert!(is_valid_host("203.0.113.20"));
        assert!(is_valid_host("relay-node.tailnet-example.ts.net"));
        assert!(is_valid_host("fd7a:115c:a1e0::1"));
        assert!(!is_valid_host("-oProxyCommand=calc"));
        assert!(!is_valid_host("a b"));
        assert!(!is_valid_host(""));
        assert!(!is_valid_host("host;ls"));
    }

    #[test]
    fn local_url_whitelist() {
        assert!(is_valid_local_url("https://localhost:47990"));
        assert!(is_valid_local_url("https://127.0.0.1:47990/pin"));
        assert!(!is_valid_local_url("https://localhost.evil.com"));
        assert!(!is_valid_local_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_valid_local_url("https://localhost:47990\" & calc"));
    }

    #[test]
    fn user_target_prefers_absolute_override() {
        let root = tempfile::tempdir().unwrap();
        let override_dir = root.path().join("override");
        let appdata = root.path().join("roaming");
        let appdata_var = || Some(appdata.clone().into_os_string());
        assert_eq!(
            config_target(Some(override_dir.clone().into_os_string()), appdata_var()),
            Some(override_dir.join("config.json")),
        );
        assert_eq!(
            config_target(Some("relative".into()), appdata_var()),
            Some(appdata.join("stream-relay-console").join("config.json")),
        );
        assert_eq!(config_target(None, None), None);
    }

    #[test]
    fn migrates_legacy_config_without_modifying_the_original() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("config.json");
        let target = root.path().join("appdata").join("config.json");
        let contents = "\u{feff}{\"relayPort\":42000,\"futureField\":true}";
        std::fs::write(&old, contents).unwrap();
        let mut loaded = load_from(Some(&target), std::slice::from_ref(&old));
        assert_eq!(loaded.source_path, target.display().to_string());
        assert!(!loaded.created_default);
        assert_eq!(loaded.config.relay_port, 42000);
        loaded.config.active_engine = "apollo".into();
        save_config(&loaded).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), contents);
        let migrated: serde_json::Value = serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
        assert_eq!(migrated["futureField"], true);
        assert_eq!(load_from(Some(&target), &[old]).config.active_engine, "apollo");
    }

    #[test]
    fn corrupt_target_is_preserved_and_legacy_fallback_is_read_only() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("config.json");
        let old = root.path().join("old.json");
        std::fs::write(&target, "{bad").unwrap();
        std::fs::write(&old, r#"{"relayPort":42000}"#).unwrap();
        let loaded = load_from(Some(&target), std::slice::from_ref(&old));
        assert_eq!(loaded.source_path, old.display().to_string());
        assert_eq!(loaded.config.relay_port, 42000);
        assert!(!loaded.warnings.is_empty());
        assert!(save_config(&loaded).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{bad");
    }

    #[test]
    fn creates_default_in_user_directory_and_falls_back_without_one() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("appdata").join("config.json");
        let loaded = load_from(Some(&target), &[]);
        assert!(loaded.created_default);
        assert!(target.is_file());
        assert!(save_config(&loaded).is_ok());
        let fallback = load_from(None, &[]);
        assert!(fallback.created_default);
        assert!(save_config(&fallback).is_err());
    }

    #[test]
    fn engine_defaults_and_persists_to_loaded_path() {
        let (cfg, warnings) = parse_config(r#"{"activeEngine":"invalid","osmiumServiceLogDir":"","osmiumInstallDir":"","relayPort":42000}"#).unwrap();
        assert_eq!(cfg.active_engine, "osmium");
        assert_eq!(cfg.relay_port, 42000);
        assert_eq!(cfg.osmium_install_dir, ConsoleConfig::default().osmium_install_dir);
        assert_eq!(warnings.len(), 2);
        assert_eq!(parse_config("{}").unwrap().0.active_engine, "osmium");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"relayPort":42000}"#).unwrap();
        let mut loaded = load_from(Some(&path), &[]);
        loaded.config.active_engine = "apollo".into();
        std::fs::write(&path, r#"{"relayPort":42001,"futureField":{"enabled":true}}"#).unwrap();
        save_config(&loaded).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["futureField"]["enabled"], true);
        let saved = load_from(Some(&path), &[]);
        assert_eq!(saved.config.active_engine, "apollo");
        assert_eq!(saved.config.relay_port, 42001);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_json_reports_error() {
        assert!(parse_config("{not json").is_err());
    }
}
