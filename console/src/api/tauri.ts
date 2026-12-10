// 类型安全的 Tauri invoke 封装：与 Rust 后端结构一一对应（serde camelCase）。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

// ---------------------------------------------------------------- 本机服务

export type ActiveEngine = "osmium" | "apollo";
export type LocalActionName = "start-osmium" | "start-apollo" | "stop" | "restart-tailscale";

export interface AppInfo {
  version: string;
  activeEngine: ActiveEngine;
  configPath: string;
  configCreated: boolean;
  configWarnings: string[];
  consoleRoot: string;
  aliyunHost: string;
  relayPort: number;
  relayEndpoint: string;
  apolloWebUrl: string;
  apolloLogPath: string;
  sshKeyPresent: boolean;
  relayNodeName: string;
  knownPeers: string[];
}

export interface ServiceInfo {
  name: string;
  label: string;
  exists: boolean;
  state: "running" | "stopped" | "start_pending" | "stop_pending" | "paused" | "unknown" | "not_found" | string;
  stateCode: number;
  startType: "manual" | "auto" | "disabled" | "boot" | "system" | "unknown" | string;
}

export interface PortInfo {
  port: number;
  listening: boolean;
  pid: number | null;
}

export interface DeviceInfo {
  name: string;
  found: boolean;
  ok: boolean;
  status: string;
}

export interface TaskInfo {
  name: string;
  action: string;
  registered: boolean | null;
}

export interface LastAction {
  requestId: string;
  action: string;
  status: string;
  exitCode: number | null;
  message: string;
  startedAt: string;
  finishedAt: string;
}

export interface OsmiumRuntimeInfo {
  serviceAutoStart: boolean | null;
  serviceDataDir: string;
  serviceProfileReady: boolean;
  processCount: number;
  session0Count: number;
  interactiveCount: number;
  installDir: string;
}

export interface LocalStatus {
  services: ServiceInfo[];
  ports: PortInfo[];
  portsChecked: boolean;
  osmiumRuntime: OsmiumRuntimeInfo;
  virtualDisplay: DeviceInfo;
  tasks: TaskInfo[];
  tasksReady: boolean;
  lastAction: LastAction | null;
  checkedAtMs: number;
  elapsedMs: number;
}

export interface ActionOutcome {
  ok: boolean;
  action: LocalActionName;
  label: string;
  via: "task" | "uac" | "";
  status: "ok" | "error" | "timeout" | "cancelled" | "failed" | "busy" | "unprotected" | string;
  exitCode: number | null;
  message: string;
  elapsedMs: number;
  services: ServiceInfo[];
  requestId: string;
}

export interface TaskOpResult {
  ok: boolean;
  cancelled: boolean;
  message: string;
  tasks: TaskInfo[];
  tasksReady: boolean;
}

// ---------------------------------------------------------------- Tailscale

export type PathKind = "direct" | "peer_relay" | "derp" | "idle" | "offline" | "unknown";

export interface PathInfo {
  kind: PathKind;
  label: string;
  detail: string;
  hitsAliyun: boolean;
}

export interface EndpointInfo {
  addr: string;
  kind: "public" | "lan" | "cgnat" | "other" | string;
}

export interface SelfInfo {
  hostName: string;
  dnsName: string;
  ips: string[];
  endpoints: EndpointInfo[];
  publicEndpoint: string | null;
  domesticDirect: boolean;
  homeDerp: string;
}

export interface PeerInfo {
  id: string;
  hostName: string;
  shortName: string;
  os: string;
  ips: string[];
  online: boolean;
  active: boolean;
  curAddr: string;
  peerRelay: string;
  relay: string;
  rxBytes: number;
  txBytes: number;
  keyExpiry: string | null;
  lastSeen: string;
  path: PathInfo;
  isRelayNode: boolean;
}

export interface TailscaleStatus {
  available: boolean;
  error: string | null;
  backendState: string;
  version: string;
  selfNode: SelfInfo;
  peers: PeerInfo[];
  totalRxBytes: number;
  totalTxBytes: number;
  checkedAtMs: number;
}

export interface PingHop {
  via: string;
  kind: PathKind;
  label: string;
  ms: number;
}

export interface PingReport {
  target: string;
  ok: boolean;
  hops: PingHop[];
  timeouts: number;
  minMs: number | null;
  avgMs: number | null;
  maxMs: number | null;
  finalLabel: string;
  hint: string | null;
  error: string | null;
  elapsedMs: number;
}

export interface RealtimeSample {
  tsMs: number;
  tailscaleRunning: boolean;
  txMbps: number | null;
  rxMbps: number | null;
  latencyMs: number | null;
  activePeers: number;
}

// ---------------------------------------------------------------- 出门前链路自检

export type CheckStatus = "ok" | "warn" | "fail" | "skip";

export interface PreflightItem {
  /** services / ports / tailscale / target / ping */
  id: string;
  title: string;
  status: CheckStatus;
  detail: string;
}

export interface PreflightTarget {
  name: string;
  ip: string;
  online: boolean;
  autoSelected: boolean;
}

export interface PreflightReport {
  overall: CheckStatus;
  headline: string;
  localReady: boolean;
  items: PreflightItem[];
  firstIssue: string | null;
  suggestion: string | null;
  target: PreflightTarget | null;
  ping: PingReport | null;
  checkedAtMs: number;
  elapsedMs: number;
}

// ---------------------------------------------------------------- Apollo

export interface LogLine {
  ts: string | null;
  level: "info" | "warning" | "error" | "fatal" | "debug" | "verbose" | "cont" | string;
  text: string;
  highlight: "error" | "connect" | "bitrate" | "virtual" | "warning" | null;
}

export interface SessionSummary {
  apolloVersion: string | null;
  appName: string | null;
  clientName: string | null;
  requestedResolution: string | null;
  requestedFps: number | null;
  captureFps: number | null;
  desktopResolution: string | null;
  clientBitrateKbps: number | null;
  hostBitrateKbps: number | null;
  bitrateNote: string | null;
  encoder: string | null;
  encoderDetail: string | null;
  connected: boolean;
  sessionState: "streaming" | "paused" | "idle" | string;
  connectedSince: string | null;
  lastDisconnectAt: string | null;
  lastEventAt: string | null;
  sessionsStarted: number;
  recentErrors: number;
  totalErrors: number;
  recentErrorSamples: string[];
  virtualDisplay: string | null;
}

export interface ApolloLogReport {
  path: string;
  exists: boolean;
  sizeBytes: number;
  modifiedMs: number | null;
  truncated: boolean;
  summary: SessionSummary;
  lines: LogLine[];
  scannedLines: number;
  filteredNoise: number;
  error: string | null;
}

export interface OsmiumLogReport {
  source: "service" | "ui" | "none";
  path: string | null;
  sizeBytes: number;
  modifiedMs: number;
  error: string | null;
  signalingRegistered: boolean;
  accountAuthenticated: boolean;
  latestRoute: {
    kind: "lan4" | "vpn4" | "vpn6" | "pub4" | "pub6" | "relay" | "unknown";
    label: string;
    endpoint: string | null;
    timestamp: string;
  } | null;
  encoder: {
    name: string;
    codec: string;
    gpu: string;
    resolution: string;
    targetFps: number;
    targetKbps: number;
  } | null;
  latestTiming: {
    effKbps: number;
    encodedFps: number;
    lossPct: number;
    encodeMs: number;
    sendMs: number;
    congestionLevel: number;
  } | null;
  warnings: LogLine[];
  errors: LogLine[];
  filteredDiagCount: number;
  lines: LogLine[];
}

// ---------------------------------------------------------------- 云端中继

export type AliyunOp = "StartRelay" | "StopRelay" | "RestartRelay" | "ApplyUdpTuning" | "RevertUdpTuning";

export interface UdpStats {
  inDatagrams: number | null;
  outDatagrams: number | null;
  noPorts: number | null;
  inErrors: number | null;
  rcvbufErrors: number | null;
  sndbufErrors: number | null;
}

export interface HealthCheck {
  ok: boolean;
  status: number | null;
  ms: number;
  body: string;
  error: string | null;
}

export interface AliyunInspect {
  ok: boolean;
  error: string | null;
  sshMs: number;
  host: string;
  relayPort: number;
  svcActive: string;
  svcEnabled: string;
  udpListening: boolean;
  udpListenProc: string;
  relayPortConfigured: number | null;
  relayEndpoints: string;
  relayConfigured: boolean;
  netIf: string;
  rxMbps: number | null;
  txMbps: number | null;
  tsCpuPct: number | null;
  tsRssMb: number | null;
  loadavg: string;
  ncpu: number | null;
  memTotalMib: number | null;
  memAvailMib: number | null;
  udp: UdpStats;
  rmemMax: number | null;
  wmemMax: number | null;
  rmemDefault: number | null;
  wmemDefault: number | null;
  tuningFile: boolean;
  tuningApplied: boolean;
  tsVersion: string;
  uptimeS: number | null;
  health: HealthCheck;
  tailnetOnline: boolean | null;
  tailnetPath: string;
  checkedAtMs: number;
}

export interface AliyunActionResult {
  ok: boolean;
  op: AliyunOp;
  label: string;
  exitCode: number | null;
  timedOut: boolean;
  elapsedMs: number;
  message: string;
  output: string[];
  rmemMax: number | null;
  wmemMax: number | null;
  svcActive: string;
  relayPortConfigured: number | null;
}

// ---------------------------------------------------------------- invoke 封装

export const isTauri = (): boolean => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

function errText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  try {
    return JSON.stringify(e);
  } catch {
    return String(e);
  }
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) throw new Error("当前不在桌面客户端环境中运行");
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw new Error(errText(e));
  }
}

export const api = {
  getDesktopWallpaper: () => call<string | null>("get_desktop_wallpaper"),
  getAppInfo: () => call<AppInfo>("get_app_info"),
  setActiveEngine: (engine: ActiveEngine) => call<ActiveEngine>("set_active_engine", { engine }),
  getOsmiumLog: (maxLines = 150, includeRaw = false, serviceOnly = false) => call<OsmiumLogReport>("get_osmium_log", { maxLines, includeRaw, serviceOnly }),
  getLocalStatus: () => call<LocalStatus>("get_local_status"),
  runLocalAction: (action: LocalActionName) => call<ActionOutcome>("run_local_action", { action }),
  installTasks: () => call<TaskOpResult>("install_tasks"),
  uninstallTasks: () => call<TaskOpResult>("uninstall_tasks"),
  openApolloWeb: () => call<void>("open_apollo_web"),
  getTailscaleStatus: () => call<TailscaleStatus>("get_tailscale_status"),
  tailscalePing: (target: string) => call<PingReport>("tailscale_ping", { target }),
  icmpPing: (ip: string) => call<number | null>("icmp_ping", { ip }),
  sampleRealtime: (pingTarget: string | null) => call<RealtimeSample>("sample_realtime", { pingTarget }),
  /** 一键链路自检；target 为空时自动选择第一个在线的非中继客户端 */
  runPreflightCheck: (target: string | null) => call<PreflightReport>("run_preflight_check", { target }),
  getApolloLog: () => call<ApolloLogReport>("get_apollo_log"),
  aliyunInspect: () => call<AliyunInspect>("aliyun_inspect"),
  aliyunAction: (op: AliyunOp) => call<AliyunActionResult>("aliyun_action", { op }),
  getDiagnosticSummary: () => call<string>("get_diagnostic_summary"),
  /** 后端生成脱敏摘要并直接写入系统剪贴板（不经 WebView 剪贴板权限） */
  copyDiagnosticSummary: () => call<string>("copy_diagnostic_summary"),
};

// ---------------------------------------------------------------- 事件

export const EVENTS = {
  actionStarted: "console://action-started",
  actionResult: "console://action-result",
  visibility: "console://visibility",
} as const;

export interface ActionStartedPayload {
  action: LocalActionName;
  label: string;
  source: "window" | "tray";
}

export async function onEvent<T>(name: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  if (!isTauri()) return () => {};
  return listen<T>(name, (e) => handler(e.payload));
}

export { errText };
