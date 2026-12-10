import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  api,
  errText,
  type ApolloLogReport,
  type OsmiumLogReport,
  type OsmiumRuntimeInfo,
  type CheckStatus,
  type PathKind,
  type PeerInfo,
  type PingReport,
  type PreflightReport,
  type ServiceInfo,
  type TailscaleStatus,
} from "../api/tauri";
import { EngineSelector } from "../components/EngineSelector";
import { useConfirm, useToast } from "../components/Feedback";
import {
  IconCheck,
  IconCloud,
  IconExternal,
  IconMonitor,
  IconNetwork,
  IconPhone,
  IconPlay,
  IconPulse,
  IconRefresh,
  IconServer,
  IconStop,
} from "../components/Icons";
import { ChartLegend, RealtimeChart, type ChartSample } from "../components/RealtimeChart";
import {
  Button,
  DockButton,
  InfoBar,
  Kpi,
  SectionTitle,
  SettingCard,
  SettingExpander,
  Spinner,
  StatusDot,
  StatusText,
  SubRow,
  Tag,
  ToggleSwitch,
  type Tone,
} from "../components/ui";
import { computeGlobal, type GlobalState } from "../lib/apolloState";
export { computeGlobal } from "../lib/apolloState";
import { useApp } from "../lib/appState";
import {
  formatBytes,
  formatKbpsAsMbps,
  formatMbps,
  formatMs,
  osText,
  relativeTime,
  serviceStateText,
  startTypeText,
} from "../lib/format";
import { useManualRefresh, useNow, usePolling } from "../lib/hooks";

const WINDOW_MS = 120_000;
const SAMPLE_MS = 2000;
const MAX_SAMPLES = 70;
const sampleStore: { samples: ChartSample[] } = { samples: [] };

function pushSample(s: ChartSample): ChartSample[] {
  const cutoff = s.t - WINDOW_MS - 4000;
  sampleStore.samples = [...sampleStore.samples.filter((x) => x.t >= cutoff), s].slice(-MAX_SAMPLES);
  return sampleStore.samples;
}

const LS_LAT = "rsc.latencyEnabled";
const LS_TARGET = "rsc.pingTarget";

function readStorage(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    /* 禁用存储或隐私模式下忽略 */
  }
}

const svcTone = (s?: ServiceInfo): Tone =>
  !s ? "muted" : s.state === "running" ? "good" : s.state.endsWith("pending") ? "warn" : s.state === "stopped" ? "bad" : "muted";

const pathTone = (k: PathKind, hitsAliyun: boolean): Tone => {
  switch (k) {
    case "direct":
      return "good";
    case "peer_relay":
      return hitsAliyun ? "info" : "warn";
    case "derp":
      return "warn";
    default:
      return "muted";
  }
};

function osmiumGlobal(
  service: ServiceInfo | undefined,
  tsService: ServiceInfo | undefined,
  runtime: OsmiumRuntimeInfo | undefined,
  log: OsmiumLogReport | null,
  ts: TailscaleStatus | null,
): GlobalState {
  if (!service || !tsService) return { label: "正在检测本机状态", tone: "muted", desc: "正在查询 OsmiumSvc 与 Tailscale 服务状态…" };
  if (service.state !== "running" || tsService.state !== "running") {
    return { label: "Osmium 组合服务未就绪", tone: "warn",
      desc: "OsmiumSvc " + serviceStateText(service.state) + " · Tailscale " + serviceStateText(tsService.state) };
  }
  if (runtime?.serviceAutoStart !== true || !runtime?.serviceProfileReady) {
    return { label: "Osmium 无界面配置待确认", tone: "warn", desc: "检查 ServiceAutoStart 与 ServiceProfile 凭据。" };
  }
  if (log?.source !== "service" || !log.signalingRegistered) {
    return { label: "Osmium 信令注册待确认", tone: "warn", desc: "可运行链路自检，单独检查无界面服务日志。" };
  }
  if (!ts?.available || ts.backendState !== "Running") {
    return { label: "Tailscale 组网未就绪", tone: "warn", desc: ts?.error ?? "正在确认 Tailscale 组网状态。" };
  }
  return { label: "Osmium 服务已就绪", tone: "good", desc: "服务日志已记录信令注册，Tailscale 已进入 Running。" };
}

function OsmiumStatus({ service, runtime, log, onGoLogs }: {
  service?: ServiceInfo;
  runtime?: OsmiumRuntimeInfo;
  log: OsmiumLogReport | null;
  onGoLogs: () => void;
}) {
  const route = log?.latestRoute;
  const encoder = log?.encoder;
  const timing = log?.latestTiming;
  const status = service?.state === "running" && log?.source === "service" && log.signalingRegistered;
  const [expanded, setExpanded] = useState(false);
  const source = log?.source === "service" ? "服务日志" : log?.source === "ui" ? "桌面日志" : "";
  return (
    <section className="card metric-card">
      <MetricHeading
        icon={<IconServer size={17} />}
        title="Osmium 无界面串流引擎"
        subtitle={["OsmiumSvc", runtime?.installDir, runtime ? `无界面 ${runtime.session0Count} 进程` : null].filter(Boolean).join(" · ")}
        status={<Tag tone={svcTone(service)}>{service ? serviceStateText(service.state) : "检测中"}</Tag>}
      />
      <div className="kpi-row">
        <Kpi label="有效码率" value={timing ? formatMbps(timing.effKbps / 1000, 1) : "—"} unit="Mbps" expanded={expanded} onClick={() => setExpanded(!expanded)} />
        <Kpi label="编码耗时" value={timing?.encodeMs.toFixed(1) ?? "—"} unit="ms" expanded={expanded} onClick={() => setExpanded(!expanded)} />
        <Kpi label="会话丢包" value={<span style={{ color: timing?.lossPct === 0 ? "var(--good)" : undefined }}>{timing?.lossPct.toFixed(1) ?? "—"}</span>} unit="%" expanded={expanded} onClick={() => setExpanded(!expanded)} />
      </div>
      <div className="mini-meta">
        <span>ServiceProfile {runtime ? (runtime.serviceProfileReady ? "已就绪" : "待准备") : "检测中"} · {status ? (log.accountAuthenticated ? "信令已鉴权" : "账号未认证") : "信令待确认"}</span>
        {route && <Tag tone={route.kind === "relay" ? "warn" : "info"} title={route.label}>{route.kind}</Tag>}
        <Tag tone="muted">{service?.startType === "manual" ? "Manual" : startTypeText(service?.startType)}</Tag>
        <button type="button" className="link-btn" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>{expanded ? "收起详情" : "查看详情"}</button>
      </div>
      {expanded && <div className="detail-rows">
        <SubRow label="ServiceProfile 凭据" description={runtime?.serviceDataDir}>
          <Tag tone={runtime?.serviceProfileReady ? "good" : "warn"}>{runtime ? (runtime.serviceProfileReady ? "已就绪" : "待准备") : "检测中"}</Tag>
          <span>ServiceAutoStart {runtime?.serviceAutoStart == null ? "未知" : runtime.serviceAutoStart ? "1" : "未开启"}</span>
        </SubRow>
        <SubRow label="Osmium 进程" description={runtime?.installDir}>
          {runtime ? "总数 " + runtime.processCount + " · Session 0 " + runtime.session0Count + " · 交互会话 " + runtime.interactiveCount : "检测中"}
        </SubRow>
        <SubRow label="信令在线状态" description={log?.error ?? source}>
          <StatusText tone={status ? "good" : "muted"}>
            {status ? (log.accountAuthenticated ? "已注册 · 账号已认证" : "已注册 · 账号未认证")
              : service?.state !== "running" ? "服务未运行" : "服务注册待确认"}
          </StatusText>
        </SubRow>
        <SubRow label="最近串流路由" description={route ? [source, route.timestamp, route.endpoint].filter(Boolean).join(" · ") : undefined}>
          {route ? <Tag tone={route.kind === "relay" ? "warn" : route.kind === "unknown" ? "muted" : "good"}>{route.label}</Tag> : "暂无记录"}
        </SubRow>
        <SubRow label="最近编码记录" description={encoder ? encoder.name + " · " + encoder.gpu : undefined}>
          <span>{encoder ? encoder.codec + " · " + encoder.resolution + " @ " + encoder.targetFps + " fps · 目标 " + formatKbpsAsMbps(encoder.targetKbps) : "暂无记录"}</span>
        </SubRow>
        <SubRow label="最近串流指标" description="4G 首次冷连若超时，可重连一次或先测延迟预热。">
          {timing && <span>{timing.encodedFps.toFixed(1)} fps · 有效 {formatKbpsAsMbps(timing.effKbps)} · 丢包 {timing.lossPct.toFixed(1)}% · 发送 {timing.sendMs.toFixed(1)} ms · 拥塞级别 {timing.congestionLevel}</span>}
          <Button size="sm" variant="standard" onClick={onGoLogs}>查看日志</Button>
        </SubRow>
      </div>}
    </section>
  );
}

function MetricHeading({ icon, title, subtitle, status }: { icon: ReactNode; title: string; subtitle: string; status: ReactNode }) {
  return (
    <div className="card-head">
      <div className="card-head-left">
        <div className="ico-box">{icon}</div>
        <div><h3 className="card-title">{title}</h3><p className="card-sub">{subtitle}</p></div>
      </div>
      {status}
    </div>
  );
}

export function OverviewPage({ onGoLogs, onGoAliyun }: { onGoLogs: () => void; onGoAliyun: () => void }) {
  const { local, localError, refreshLocal, actionBusy, runAction, visible, info, actionEpoch, activeEngine, setActiveEngine, engineSaving } = useApp();
  const osmiumSelected = activeEngine === "osmium";
  const engineName = osmiumSelected ? "Osmium" : "Apollo";
  const startAction = osmiumSelected ? "start-osmium" : "start-apollo";
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const [ts, setTs] = useState<TailscaleStatus | null>(null);
  const [log, setLog] = useState<ApolloLogReport | null>(null);
  const [osmiumLog, setOsmiumLog] = useState<OsmiumLogReport | null>(null);
  const [preflightOpen, setPreflightOpen] = useState(false);
  const [opening, setOpening] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [pings, setPings] = useState<Record<string, PeerPing>>({});
  const [wallpaper, setWallpaper] = useState<string | null>(null);
  const [wallpaperRevision, setWallpaperRevision] = useState(0);
  useEffect(() => {
    if (!visible) return;
    let current = true;
    void api.getDesktopWallpaper().then(url => {
      if (current) setWallpaper(url);
    }).catch(() => { if (current) setWallpaper(null); });
    return () => { current = false; };
  }, [visible, wallpaperRevision]);
  const [knownHost, setKnownHost] = useState("");

  const apollo = local?.services.find((s) => s.name === "ApolloService");
  const osmium = local?.services.find((s) => s.name === "OsmiumSvc");
  const tsSvc = local?.services.find((s) => s.name === "Tailscale");
  const auxRemote = local?.services.find((s) => s.name === "GameViewerService");
  const tsRunning = tsSvc?.state === "running";
  const apolloRunning = apollo?.state === "running";
  const osmiumRunning = osmium?.state === "running";
  const otherRunning = osmiumSelected ? apolloRunning : osmiumRunning;
  const otherState = (osmiumSelected ? apollo : osmium)?.state;
  const otherInactive = otherState === "stopped" || otherState === "not_found";
  const allRunning = (osmiumSelected ? osmiumRunning : apolloRunning) && tsRunning && otherInactive;

  const tsSeqRef = useRef(0);
  const logSeqRef = useRef(0);
  const loadTs = useCallback(async () => {
    const seq = ++tsSeqRef.current;
    try {
      const next = await api.getTailscaleStatus();
      if (seq !== tsSeqRef.current) return;
      setTs(next);
      if (next.available && next.selfNode.hostName) setKnownHost(next.selfNode.hostName);
    } catch (e) {
      if (seq !== tsSeqRef.current) return;
      setTs((prev) => (prev ? { ...prev, available: false, error: errText(e) } : null));
    }
  }, []);
  const loadLog = useCallback(async () => {
    const seq = ++logSeqRef.current;
    try {
      const next = await api.getApolloLog();
      if (seq !== logSeqRef.current) return;
      setLog(next);
    } catch {
      if (seq === logSeqRef.current) setLog(null);
    }
  }, []);

  const tsPoll = usePolling(loadTs, 5000, visible);
  const loadOsmiumLog = useCallback(async () => {
    try {
      setOsmiumLog(await api.getOsmiumLog(1, false, true));
    } catch {
      setOsmiumLog(null);
    }
  }, []);
  const logPoll = usePolling(loadLog, 5000, visible && !osmiumSelected);
  const osmiumPoll = usePolling(loadOsmiumLog, 5000, visible && osmiumSelected);
  const [manualTs, manualTsBusy] = useManualRefresh(tsPoll.refresh);
  const [refreshAll, refreshing] = useManualRefresh(async () => {
    setWallpaperRevision(n => n + 1);
    await Promise.all([refreshLocal(), tsPoll.refresh(), osmiumSelected ? osmiumPoll.refresh() : logPoll.refresh()]);
  });

  useEffect(() => {
    if (actionEpoch > 0) {
      void tsPoll.refresh();
      void (osmiumSelected ? osmiumPoll.refresh() : logPoll.refresh());
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [actionEpoch]);

  const global = osmiumSelected
    ? osmiumGlobal(osmium, tsSvc, local?.osmiumRuntime, osmiumLog, ts)
    : computeGlobal(apollo, tsSvc, log, ts, local?.portsChecked ? local.ports : null);
  const streaming = !!log?.summary.connected && apolloRunning;

  const onStop = async () => {
    if (streaming || osmiumRunning || (osmiumSelected && apolloRunning)) {
      const ok = await confirm({
        title: "停止远程服务？",
        body: "将停止 Osmium、Apollo 和 Tailscale，正在连接的客户端会断开。",
        confirmText: "停止远程",
        danger: true,
      });
      if (!ok) return;
    }
    await runAction("stop");
  };

  const onOpenApollo = async () => {
    setOpening(true);
    try {
      await api.openApolloWeb();
    } catch (e) {
      toast.push("error", "无法打开 Apollo 管理页", errText(e));
    } finally {
      setOpening(false);
    }
  };

  const ports = local?.ports ?? [47984, 47989, 47990, 48010].map((port) => ({ port, listening: false, pid: null }));
  const listeningCount = ports.filter((p) => p.listening).length;
  const selfIp = ts?.available ? ts.selfNode.ips.find((i) => i.includes(".")) : null;
  const s = log?.summary;
  const sessionLabel = !apolloRunning ? "未运行" : streaming ? "串流中" : s?.sessionState === "paused" ? "已暂停" : "空闲";
  const sessionTone: Tone = streaming ? "good" : !apolloRunning ? "muted" : s?.sessionState === "paused" ? "warn" : "muted";

  const engineService = osmiumSelected ? osmium : apollo;
  const engineRunning = engineService?.state === "running";
  const fullyStopped = [osmium, apollo, tsSvc].every((svc) => svc?.state === "stopped" || svc?.state === "not_found") && !otherRunning;
  const onlinePeers = ts?.available ? ts.peers.filter((p) => p.online) : [];
  const streamingPeer = onlinePeers.find((p) => p.active && !p.isRelayNode);
  const route = osmiumSelected ? osmiumLog?.latestRoute : null;
  // Osmium 日志没有会话开关，只用近期服务日志与活跃连接推定正在串流。
  const osmiumStreaming = allRunning && osmiumLog?.source === "service" && !!osmiumLog.latestTiming
    && !!route && !!streamingPeer && Date.now() - osmiumLog.modifiedMs < 45_000;
  const isStreaming = allRunning && (osmiumSelected ? osmiumStreaming : streaming);
  const checking = !local || (!fullyStopped && !otherRunning && global.tone === "muted");
  const heroLabel = checking ? "检测中" : fullyStopped ? "已停止" : isStreaming ? "串流中" : !otherInactive || global.tone !== "good" ? "异常" : "在线";
  const heroTone: Tone = checking || fullyStopped ? "muted" : heroLabel === "异常" ? "warn" : "good";
  const streamDevice = (!osmiumSelected && s?.clientName) || streamingPeer?.hostName || streamingPeer?.shortName || "远程设备";
  const streamRoute = route?.label || streamingPeer?.path.label;
  const latency = streamingPeer ? pings[streamingPeer.id]?.report : undefined;
  const stopSelected = engineRunning && !otherRunning;
  const busy = !!actionBusy || restarting;
  const startDisabled = !info || engineSaving || busy;
  const relayPeer = onlinePeers.find((p) => p.isRelayNode);
  const relayPing = relayPeer ? pings[relayPeer.id]?.report : undefined;
  const relayEndpoint = info?.relayEndpoint || "未配置";
  const domesticDirect = !!ts?.available && ts.selfNode.domesticDirect;

  const restartEngine = async () => {
    const ok = await confirm({
      title: `重启 ${engineName}？`,
      body: "将先停止本机远程服务，再启动当前引擎与 Tailscale，现有连接会短暂中断。",
      confirmText: "重启",
    });
    if (!ok) return;
    setRestarting(true);
    try {
      if ((await runAction("stop"))?.ok) await runAction(startAction);
    } finally {
      setRestarting(false);
    }
  };

  const doPing = async (p: PeerInfo) => {
    const target = p.ips.find((i) => i.includes(".")) ?? p.shortName;
    setPings((m) => ({ ...m, [p.id]: { busy: true } }));
    try {
      const report = await api.tailscalePing(target);
      setPings((m) => ({ ...m, [p.id]: { busy: false, report } }));
    } catch (e) {
      setPings((m) => ({ ...m, [p.id]: { busy: false, error: errText(e) } }));
    }
  };

  return (
    <div>
      {dialog}
      <PreflightSection
        key={activeEngine}
        ts={ts}
        actionBusy={busy}
        opened={preflightOpen}
        onOpen={() => setPreflightOpen(true)}
        onConfirmRestart={confirm}
        onRestartTailscale={() => runAction("restart-tailscale")}
        renderHero={(preflight) => (
          <>
            <header className="page-heading">
              <div className="heading-identity">
                <Tag tone={heroTone} title={global.desc}>{heroLabel}</Tag>
                <h1>{knownHost ? knownHost.toUpperCase() : "LOCAL HOST"}</h1>
                <span className="host-ip" title={selfIp ? "当前 Tailscale 地址" : "未读取到本机 Tailscale 地址"}>{selfIp ?? "未连接"}</span>
              </div>
              <EngineSelector value={activeEngine} disabled={startDisabled} onChange={engine => void setActiveEngine(engine)} />
            </header>
            <section className="hero-shell" aria-label="本机串流控制">
              <div className="wallpaper-stage" data-stopped={fullyStopped}>
                <div className="wallpaper-surface">
                  {wallpaper && <img src={wallpaper} alt="" draggable={false} onError={() => setWallpaper(null)} />}
                </div>
                {isStreaming ? (
                  <div className="stream-overlay">
                    <strong>{streamDevice} 正在串流</strong>
                    <span>{[engineName, streamRoute, latency?.ok && latency.avgMs != null ? formatMs(latency.avgMs) : null].filter(Boolean).join(" · ")}</span>
                  </div>
                ) : fullyStopped ? (
                  <span className="wallpaper-caption">串流服务已停止 · 点击下方一键启动</span>
                ) : engineRunning && (
                  <span className="wallpaper-caption" title={streamRoute}>{[engineName, route?.kind].filter(Boolean).join(" · ")}</span>
                )}
              </div>
              <div className="hero-dock" role="group" aria-label="本机快捷操作">
                <DockButton className={stopSelected ? "dock-primary danger" : "dock-primary"} icon={stopSelected ? <IconStop size={15} /> : <IconPlay size={15} />} disabled={startDisabled}
                  loading={actionBusy === "stop" || actionBusy === startAction} onClick={() => void (stopSelected ? onStop() : runAction(startAction))}>
                  {stopSelected ? "一键停止远程" : `一键启动 ${engineName}`}
                </DockButton>
                <DockButton icon={<IconRefresh size={15} />} disabled={busy} loading={actionBusy === "restart-tailscale"} onClick={() => void runAction("restart-tailscale")} title="重启 Tailscale，清除过期 disco key 缓存">重启 Tailscale</DockButton>
                <DockButton icon={<IconPulse size={15} />} disabled={busy || preflight.busy} loading={preflight.running} onClick={preflight.run}>链路自检</DockButton>
                <DockButton icon={<IconExternal size={15} />} loading={opening} onClick={() => void onOpenApollo()} title={info?.apolloWebUrl}>Apollo 管理页</DockButton>
                <DockButton className="dock-icon-only" icon={<IconRefresh size={15} />} loading={refreshing} onClick={() => void refreshAll()} aria-label="刷新状态" title="刷新状态" />
              </div>
            </section>
          </>
        )}
        notices={
          <>
            {global.tone === "warn" && !fullyStopped && !otherRunning && !localError && <InfoBar tone="warn" title={global.label} className="mt-3">{global.desc}</InfoBar>}
            {otherRunning && (
              <InfoBar tone="warn" title={(osmiumSelected ? "Apollo" : "Osmium") + " 当前正在运行"} className="mt-3">
                点击「一键启动 {engineName}」会先停止另一引擎，现有串流可能断开。
                <Button size="sm" variant="subtle" disabled={busy} onClick={() => void onStop()}>停止远程</Button>
              </InfoBar>
            )}
            {stopSelected && !tsRunning && (
              <div className="flex justify-end pt-2"><button type="button" className="link-btn" disabled={startDisabled} onClick={() => void runAction(startAction)}>补齐远程服务</button></div>
            )}
            {!otherRunning && !engineRunning && tsRunning && (
              <div className="flex justify-end pt-2"><button type="button" className="link-btn" disabled={busy} onClick={() => void onStop()}>停止远程服务</button></div>
            )}
            {localError && <InfoBar tone="bad" title="本机状态读取失败" className="mt-3">{localError}</InfoBar>}
          </>
        }
      />

      <SectionTitle extra={
        <>
          {allRunning && <button type="button" className="link-btn" disabled={startDisabled} onClick={() => void restartEngine()}>重启当前引擎</button>}
          {!preflightOpen && <button type="button" className="link-btn" onClick={() => setPreflightOpen(true)}>自检设置</button>}
        </>
      }>本机核心状态</SectionTitle>
      <div className="bento-2">
        {osmiumSelected ? (
          <OsmiumStatus service={osmium} runtime={local?.osmiumRuntime} log={osmiumLog} onGoLogs={onGoLogs} />
        ) : (
          <section className="card metric-card">
            <MetricHeading icon={<IconMonitor size={17} />} title="Apollo + SudoVDA 虚拟屏引擎" subtitle={`ApolloService · ${ports.map((p) => p.port).join(" / ")}`}
              status={<Tag tone={svcTone(apollo)}>{apollo ? serviceStateText(apollo.state) : "检测中"}</Tag>} />
            <div className="kpi-row">
              <Kpi label="监听端口" value={local?.portsChecked ? `${listeningCount}/4` : "—"} />
              <Kpi label="虚拟显示驱动" value={<span className="text-[13.5px]">{local?.virtualDisplay.found ? "SudoVDA" : "—"}</span>} />
              <Kpi label="会话码率" value={formatMbps((s?.hostBitrateKbps ?? s?.clientBitrateKbps ?? NaN) / 1000)} unit="Mbps" />
            </div>
            <div className="mini-meta">
              <span>{local?.virtualDisplay.found ? (local.virtualDisplay.ok ? "SudoVDA 驱动正常" : local.virtualDisplay.status) : local ? "未找到虚拟屏" : "正在检测虚拟屏"}</span>
              <Tag tone="muted">{apollo?.startType === "manual" ? "Manual" : startTypeText(apollo?.startType)}</Tag>
              <button type="button" className="link-btn" onClick={onGoLogs}>查看日志</button>
            </div>
            <details className="metric-details">
              <summary>端口、备用服务与最近会话</summary>
              <div className="detail-rows">
                <SubRow label="串流端口状态" description="Apollo HTTPS / HTTP / RTSP / Control">
                  <div className="flex flex-wrap items-center justify-end gap-1.5">
                    {ports.map((p) => (
                      <span
                        key={p.port}
                        className="inline-flex items-center gap-1.5 rounded-[4px] border border-[var(--border-divider)] bg-[var(--bg-card)] px-2 py-0.5 font-mono text-[12px]"
                        title={p.listening ? `端口 ${p.port} 监听中（PID ${p.pid ?? "-"}）` : local?.portsChecked ? `端口 ${p.port} 未监听` : `端口 ${p.port} 状态未知`}
                      >
                        <StatusDot tone={p.listening ? "good" : "muted"} className="h-1.5 w-1.5" />
                        <span className={p.listening ? "text-[var(--text-primary)]" : "text-[var(--text-tertiary)]"}>{p.port}</span>
                      </span>
                    ))}
                  </div>
                </SubRow>
                <SubRow label="虚拟显示器驱动 (SudoVDA)">
                  {local ? (
                    <StatusText tone={local.virtualDisplay.ok ? "good" : local.virtualDisplay.found ? "warn" : "bad"}>
                      {local.virtualDisplay.found ? (local.virtualDisplay.ok ? "驱动正常" : local.virtualDisplay.status) : "未找到"}
                    </StatusText>
                  ) : (
                    "-"
                  )}
                </SubRow>
                <SubRow label="其他远程备用服务" description="与 Apollo 互不干扰">
                  <StatusText tone={svcTone(auxRemote)}>{auxRemote ? (auxRemote.exists ? serviceStateText(auxRemote.state) : "未安装") : "-"}</StatusText>
                </SubRow>
                <SubRow label="服务启动策略" description="仅在手动启停远程时变更运行状态">
                  <span>
                    Apollo {apollo ? startTypeText(apollo.startType) : "-"} / Tailscale {tsSvc ? startTypeText(tsSvc.startType) : "-"}
                  </span>
                </SubRow>

                <SubRow label="最近串流会话" description={log?.error ?? (log ? `${s?.clientName ?? "暂无客户端记录"} · ${s?.appName ?? "-"} · ${s?.requestedResolution ?? "-"} ${s?.requestedFps ? `${s.requestedFps} fps` : ""} · 码率上限 ${formatKbpsAsMbps(s?.hostBitrateKbps)} · ${s?.encoder ?? "-"}${s?.recentErrors ? ` · 错误 ${s.recentErrors} 条` : ""}` : "正在解析 sunshine.log…")}>
                  <Tag tone={sessionTone}>{sessionLabel}</Tag>
                </SubRow>
              </div>
            </details>
            {s?.bitrateNote && <InfoBar tone={s.bitrateNote.includes("1/4") || s.bitrateNote.includes("偏低") ? "warn" : "info"} title="码率提示">{s.bitrateNote}</InfoBar>}
          </section>
        )}

        <section className="card metric-card">
          <MetricHeading icon={<IconNetwork size={17} />} title="Tailscale 组网与出口"
            subtitle={ts?.available ? `${ts.selfNode.hostName} · v${ts.version} · ${ts.selfNode.publicEndpoint ?? "出口探测中"}` : `Tailscale · ${tsSvc ? serviceStateText(tsSvc.state) : "检测中"}`}
            status={<Tag tone={domesticDirect ? "good" : svcTone(tsSvc)}>{domesticDirect ? "国内直连" : tsSvc ? serviceStateText(tsSvc.state) : "检测中"}</Tag>} />
          <div className="kpi-row">
            <Kpi label="在线节点" value={ts?.available ? `${onlinePeers.length}/${ts.peers.length}` : "—"} />
            <Kpi label="中继延迟" value={relayPeer && pings[relayPeer.id]?.busy ? "测速中" : relayPing?.ok && relayPing.avgMs != null ? Math.round(relayPing.avgMs) : "—"} unit={relayPing?.ok && relayPing.avgMs != null ? "ms" : undefined} />
            <Kpi label="组网版本" value={<span className="text-[13.5px]">{ts?.available ? ts.version : "—"}</span>} />
          </div>
          <div className="mini-meta">
            <span>云端中继 · <span className="font-mono">{relayEndpoint}</span></span>
            {relayPeer && <button type="button" className="link-btn" disabled={pings[relayPeer.id]?.busy} onClick={() => void doPing(relayPeer)}>测中继延迟</button>}
            <button type="button" className="link-btn" onClick={onGoAliyun}>管理中继 →</button>
          </div>
        </section>
      </div>

      <SectionTitle extra={
        <>
          {ts?.available && <span className="section-sub">{onlinePeers.length} 台在线</span>}
          <Button size="sm" variant="subtle" icon={<IconRefresh size={13} />} loading={manualTsBusy} onClick={() => void manualTs()}>刷新设备</Button>
        </>
      }>我的设备</SectionTitle>
      <p className="device-hint">4G 首次连接超时，可重连一次，或先测延迟预热。</p>
      <PeersSection ts={ts} tsRunning={tsRunning} pings={pings} knownPeers={info?.knownPeers ?? []} onPing={(p) => void doPing(p)} />

      <SectionTitle>实时吞吐与延迟</SectionTitle>
      <RealtimeSection ts={ts} tsRunning={tsRunning} visible={visible} aliyunHost={info?.aliyunHost ?? ""} />
    </div>
  );
}

// ---------------------------------------------------------------- 出门前一键链路自检

const checkTone = (s: CheckStatus): Tone => (s === "ok" ? "good" : s === "warn" ? "warn" : s === "fail" ? "bad" : "muted");
const checkText: Record<CheckStatus, string> = { ok: "通过", warn: "留意", fail: "失败", skip: "跳过" };
const AUTO_TARGET = "";

interface RecoveryCompare {
  targetLabel: string;
  before: PingReport;
  after: PingReport | null;
  actionOk: boolean;
  actionMessage: string;
  finishedAtMs: number;
}

function PreflightSection({
  ts,
  actionBusy,
  onConfirmRestart,
  onRestartTailscale,
  renderHero,
  notices,
  opened,
  onOpen,
}: {
  ts: TailscaleStatus | null;
  renderHero: (control: { run: () => void; busy: boolean; running: boolean }) => ReactNode;
  notices: ReactNode;
  opened: boolean;
  onOpen: () => void;
  actionBusy: boolean;
  onConfirmRestart: ReturnType<typeof useConfirm>["confirm"];
  onRestartTailscale: () => Promise<import("../api/tauri").ActionOutcome | null>;
}) {
  const [busy, setBusy] = useState(false);
  const [recovering, setRecovering] = useState(false);
  const [report, setReport] = useState<PreflightReport | null>(null);
  const [compare, setCompare] = useState<RecoveryCompare | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [target, setTarget] = useState<string>(AUTO_TARGET);
  // 同步忙碌锁防连点（state 更新前的二次点击也会被拦下）；代次号丢弃过期结果
  const busyRef = useRef(false);
  const seqRef = useRef(0);
  const now = useNow(15_000, !!report || !!compare);

  useEffect(
    () => () => {
      seqRef.current += 1;
    },
    [],
  );

  const clients = useMemo(
    () =>
      (ts?.peers ?? [])
        .filter((p) => !p.isRelayNode)
        .map((p) => ({
          value: p.ips.find((i) => i.includes(".")) ?? p.shortName,
          label: `${p.shortName}${p.online ? "" : "（离线）"}`,
          online: p.online,
        })),
    [ts],
  );
  const effectiveTarget = clients.some((c) => c.value === target) ? target : AUTO_TARGET;
  const compareTarget = useMemo(() => {
    if (effectiveTarget) return clients.find((c) => c.value === effectiveTarget) ?? null;
    return clients.find((c) => c.online) ?? null;
  }, [clients, effectiveTarget]);

  const run = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    const seq = ++seqRef.current;
    setBusy(true);
    setError(null);
    try {
      const next = await api.runPreflightCheck(effectiveTarget || null);
      if (seq !== seqRef.current) return;
      setReport(next);
    } catch (e) {
      if (seq !== seqRef.current) return;
      setError(errText(e));
    } finally {
      busyRef.current = false;
      if (seq === seqRef.current) setBusy(false);
    }
  };

  const runCompareRecover = async () => {
    if (busyRef.current || !compareTarget) return;
    busyRef.current = true;
    const seq = ++seqRef.current;
    setRecovering(true);
    setError(null);
    try {
      const before = await api.tailscalePing(compareTarget.value);
      if (seq !== seqRef.current) return;
      const beforeSummary = before.ok
        ? `当前路径：${before.finalLabel}，平均 ${formatMs(before.avgMs)}（超时 ${before.timeouts} 次）`
        : `当前测速失败：${before.error ?? `无响应（超时 ${before.timeouts} 次）`}`;
      const ok = await onConfirmRestart({
        title: `对「${compareTarget.label}」执行恢复并复测？`,
        body: `${beforeSummary}。确认后将重启本机 Tailscale 清理 disco key 缓存（不中断 Apollo），并在重启完成后自动再测一次以对比前后变化。`,
        confirmText: "重启并复测",
      });
      if (!ok || seq !== seqRef.current) return;

      const outcome = await onRestartTailscale();
      if (seq !== seqRef.current) return;
      const actionOk = !!outcome?.ok;
      const actionMessage = outcome?.message ?? "未收到重启动作回执";
      let after: PingReport | null = null;
      if (actionOk) {
        await new Promise((r) => window.setTimeout(r, 2000));
        if (seq !== seqRef.current) return;
        after = await api.tailscalePing(compareTarget.value);
        if (seq !== seqRef.current) return;
      }
      setCompare({
        targetLabel: compareTarget.label,
        before,
        after,
        actionOk,
        actionMessage,
        finishedAtMs: Date.now(),
      });
    } catch (e) {
      if (seq !== seqRef.current) return;
      setError(errText(e));
    } finally {
      busyRef.current = false;
      if (seq === seqRef.current) setRecovering(false);
    }
  };

  const anyBusy = busy || recovering;
  const overallTone: Tone = report ? checkTone(report.overall) : "muted";
  const description = recovering
    ? "正在执行「基线测速 → 重启 Tailscale → 恢复后复测」前后对照流程…"
    : busy
      ? "正在依次核验本机服务、串流端口、Tailscale 登录、目标设备与端到端延迟…（含 tailscale ping，约 5–25 秒）"
      : report
        ? `${report.headline} · ${relativeTime(report.checkedAtMs, now)} · 耗时 ${(report.elapsedMs / 1000).toFixed(1)} 秒`
        : "出门前一键核验：本机双服务 → 串流端口 → Tailscale 登录 → 手机在线 → 实测 tailscale ping";

  return (
    <>
      {renderHero({ run: () => { onOpen(); void run(); }, busy: anyBusy, running: busy })}
      {notices}
      {opened && <div className="mt-3">
        <SettingCard
          icon={anyBusy ? <Spinner className="h-4 w-4" /> : <IconCheck size={18} />}
          title={
            <span className="inline-flex items-center gap-2">
              <span>出门前链路自检</span>
              {report && !anyBusy && <Tag tone={overallTone}>{checkText[report.overall]}</Tag>}
            </span>
          }
          description={description}
          extra={
            <>
              <select
                value={effectiveTarget}
                onChange={(e) => setTarget(e.target.value)}
                disabled={anyBusy}
                className="win-input h-[28px] max-w-[180px] px-2 text-[12px] disabled:opacity-45"
                aria-label="自检目标设备"
                title="端到端实测目标"
              >
                <option value={AUTO_TARGET}>自动选择在线客户端</option>
                {clients.map((c) => (
                  <option key={c.value} value={c.value}>
                    {c.label}
                  </option>
                ))}
              </select>
              <Button
                size="sm"
                variant={report && report.overall !== "ok" ? "accent" : "standard"}
                icon={<IconPulse size={13} />}
                loading={busy}
                disabled={anyBusy || actionBusy}
                title={actionBusy ? "本机服务操作执行中，完成后再自检" : undefined}
                onClick={() => void run()}
              >
                {busy ? "自检中…" : "一键链路自检"}
              </Button>
              <Button
                size="sm"
                variant="subtle"
                icon={<IconRefresh size={13} />}
                loading={recovering}
                disabled={anyBusy || actionBusy || !compareTarget || !compareTarget.online}
                title={
                  !compareTarget || !compareTarget.online
                    ? "需至少有 1 台在线客户端设备才可执行前后对照恢复"
                    : "先测当前路径与延迟，确认后重启 Tailscale 清缓存并自动复测对比"
                }
                onClick={() => void runCompareRecover()}
              >
                {recovering ? "恢复对照中…" : "复测并恢复"}
              </Button>
            </>
          }
        >
          {(report || compare || error) && !anyBusy ? (
            <div className="space-y-2 px-4 py-3 text-[12.5px]">
              {error ? (
                <div className="text-[var(--status-bad)]">自检/恢复失败：{error}</div>
              ) : null}
              {report ? (
                <>
                  <div className="grid grid-cols-1 gap-x-6 gap-y-1.5 sm:grid-cols-2">
                    {report.items.map((it, idx) => (
                      <div
                        key={it.id}
                        className={`flex min-w-0 items-start gap-2 ${it.id === report.firstIssue ? "font-medium" : ""}`}
                        title={it.detail}
                      >
                        <StatusDot tone={checkTone(it.status)} className="mt-[5px] h-2 w-2 shrink-0" />
                        <span className="shrink-0 text-[var(--text-primary)]">
                          {idx + 1}. {it.title}
                        </span>
                        <span className="min-w-0 truncate text-[var(--text-secondary)]">
                          {it.status === "ok" ? "" : `${checkText[it.status]} · `}
                          {it.detail}
                        </span>
                      </div>
                    ))}
                  </div>
                  {report.suggestion && (
                    <InfoBar tone={report.overall === "fail" ? "bad" : "warn"} title="修复建议">
                      {report.suggestion}
                    </InfoBar>
                  )}
                </>
              ) : null}
              {compare ? (
                <div className="rounded-[6px] border border-[var(--border-divider)] bg-[var(--bg-subtle)] p-2.5 text-[12px]">
                  <div className="mb-1.5 flex items-center justify-between gap-2">
                    <span className="font-medium text-[var(--text-primary)]">
                      恢复前后对照 · {compare.targetLabel}
                    </span>
                    <span className="text-[12px] text-[var(--text-tertiary)]">
                      {relativeTime(compare.finishedAtMs, now)} · {compare.actionOk ? "重启已完成" : `重启未确认（${compare.actionMessage}）`}
                    </span>
                  </div>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <div className="rounded-[4px] border border-[var(--border-divider)] bg-[var(--bg-card)] px-2.5 py-1.5">
                      <div className="text-[12px] text-[var(--text-tertiary)]">恢复前（基线）</div>
                      <div className="mt-0.5 font-mono text-[var(--text-primary)]">
                        {compare.before.ok
                          ? `${compare.before.finalLabel} · 均 ${formatMs(compare.before.avgMs)} · 超时 ${compare.before.timeouts}`
                          : compare.before.error ?? `无响应（超时 ${compare.before.timeouts} 次）`}
                      </div>
                    </div>
                    <div className="rounded-[4px] border border-[var(--border-divider)] bg-[var(--bg-card)] px-2.5 py-1.5">
                      <div className="text-[12px] text-[var(--text-tertiary)]">恢复后（复测）</div>
                      <div className="mt-0.5 font-mono text-[var(--text-primary)]">
                        {compare.after
                          ? compare.after.ok
                            ? `${compare.after.finalLabel} · 均 ${formatMs(compare.after.avgMs)} · 超时 ${compare.after.timeouts}`
                            : compare.after.error ?? `无响应（超时 ${compare.after.timeouts} 次）`
                          : "未执行复测（重启未确认成功，避免连续重启）"}
                      </div>
                    </div>
                  </div>
                </div>
              ) : null}
            </div>
          ) : null}
        </SettingCard>
      </div>}
    </>
  );
}

// ---------------------------------------------------------------- Tailnet 设备列表

interface PeerPing {
  busy: boolean;
  report?: PingReport;
  error?: string;
}

function PeersSection({ ts, tsRunning, pings, knownPeers, onPing }: {
  ts: TailscaleStatus | null;
  tsRunning: boolean;
  pings: Record<string, PeerPing>;
  knownPeers: string[];
  onPing: (peer: PeerInfo) => void;
}) {
  const devices = tsRunning && ts?.available ? ts.peers : [];
  const normalize = (name: string) => name.toLowerCase().replace(/[\s_-]/g, "");
  // 配置里列出的节点即使离线也固定展示；未配置时只展示实际发现的节点
  const known = knownPeers.map(name => ({
    name,
    peer: devices.find(p => [p.hostName, p.shortName].some(alias => normalize(alias) === normalize(name))),
  }));
  const unknownStatus = !tsRunning ? "组网未启动" : !ts ? "检测中" : ts.available ? "未发现" : "状态未知";
  return (
    <>
      {tsRunning && ts && !ts.available && <InfoBar tone="bad" title="Tailscale 状态异常">{ts.error ?? "无法读取设备列表"}</InfoBar>}
      {!tsRunning && <InfoBar tone="info" title="Tailscale 未运行">启动组网后这里会列出 Tailnet 中的设备。</InfoBar>}
      <div className="device-grid">
        {known.map(({ name, peer }) => peer ? (
          <PeerCard key={peer.id} name={name} peer={peer} ping={pings[peer.id]} onPing={() => onPing(peer)} />
        ) : (
          <article className="card device-card" key={name}>
            <div className="dev-top"><span className="dev-name">{name}</span><Tag tone="muted">{unknownStatus}</Tag></div>
            <div><Tag tone="muted">路径未知</Tag></div>
            <p className="card-sub">↓ — · ↑ —</p>
            <div className="dev-bottom"><span className="card-sub">暂无延迟数据</span><Button size="sm" disabled>测延迟</Button></div>
          </article>
        ))}
        {devices.filter(p => !known.some(d => d.peer === p)).map(p => (
          <PeerCard key={p.id} peer={p} ping={pings[p.id]} onPing={() => onPing(p)} />
        ))}
      </div>
    </>
  );
}

function PeerCard({
  name,
  peer: p,
  ping,
  onPing,
}: {
  name?: string;
  peer: PeerInfo;
  ping?: { busy: boolean; report?: PingReport; error?: string };
  onPing: () => void;
}) {
  const r = ping?.report;
  const ip = p.ips.find((i) => i.includes(".")) ?? "-";
  const onlineDesc = p.online
    ? p.active
      ? "在线 · 活跃"
      : "在线"
    : `离线${p.lastSeen && !p.lastSeen.startsWith("0001") ? `（${relativeTime(Date.parse(p.lastSeen))}）` : ""}`;

  const mobile = /android|ios/i.test(p.os);
  const DeviceIcon = p.isRelayNode ? IconCloud : mobile ? IconPhone : IconMonitor;

  return (
    <article className={p.online ? "card device-card" : "card device-card device-offline"}>
      <div className="dev-top">
        <div className="card-head-left">
          <div className={`ico-box ${!p.online ? "muted" : p.active ? "good" : ""}`} title={p.isRelayNode ? "中继节点" : osText(p.os)}><DeviceIcon size={16} /></div>
          <div><div className="dev-name">{name ?? p.shortName}</div><div className="dev-ip">{ip}</div></div>
        </div>
        <Tag tone={p.online ? "good" : "muted"} title={onlineDesc}>{p.online ? "在线" : "离线"}</Tag>
      </div>
      <div className="flex flex-wrap gap-1.5">
        <Tag tone={pathTone(p.path.kind, p.path.hitsAliyun)} title={p.path.detail || onlineDesc}>{p.path.label}</Tag>
        {p.isRelayNode && <Tag tone="info">中继节点</Tag>}
      </div>
      <p className="card-sub font-mono tabular-nums" title={p.path.detail || undefined}>↓ {formatBytes(p.rxBytes)} · ↑ {formatBytes(p.txBytes)}</p>
      <div className="dev-bottom">
        <span className={r?.ok && r.avgMs != null ? "ping-val" : "ping-val muted"}>{r?.ok && r.avgMs != null ? formatMs(r.avgMs) : p.online ? "延迟待测" : "未连接"}</span>
        <Button size="sm" variant="standard" icon={<IconPulse size={13} />} loading={ping?.busy} disabled={!p.online} onClick={onPing}>测延迟</Button>
      </div>
      {(r || ping?.error) && !ping?.busy ? (
        <div className="break-words border-t border-[var(--border-divider)] pt-2.5 text-[12px]">
          {ping?.error ? (
            <span className="text-[var(--status-bad)]">测速失败：{ping.error}</span>
          ) : r && r.ok ? (
            <div className="space-y-2">
              <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-[var(--text-secondary)]">
                <span>
                  最小 <b className="font-mono font-semibold text-[var(--status-good)] tabular-nums">{formatMs(r.minMs)}</b>
                </span>
                <span>
                  平均 <b className="font-mono font-semibold text-[var(--text-primary)] tabular-nums">{formatMs(r.avgMs)}</b>
                </span>
                <span>
                  最大 <b className="font-mono font-medium text-[var(--text-primary)] tabular-nums">{formatMs(r.maxMs)}</b>
                </span>
                <span>
                  路径 <b className="font-medium text-[var(--text-primary)]">{r.finalLabel}</b>
                </span>
                {r.timeouts > 0 && <span className="text-[var(--status-warn)]">超时 {r.timeouts} 次</span>}
              </div>
              <div className="flex flex-wrap gap-1.5">
                {r.hops.map((h, i) => (
                  <span
                    key={i}
                    className="inline-flex items-center gap-1.5 rounded-[4px] border border-[var(--border-divider)] bg-[var(--bg-card)] px-2 py-0.5 font-mono text-[12px] text-[var(--text-secondary)]"
                    title={h.via}
                  >
                    <StatusDot tone={h.kind === "direct" ? "good" : h.kind === "peer_relay" ? "info" : "warn"} className="h-1.5 w-1.5" />
                    <span className="font-sans">{h.kind === "direct" ? "直连" : h.kind === "peer_relay" ? "中继" : "DERP"}</span>
                    <span>{Math.round(h.ms)} ms</span>
                  </span>
                ))}
              </div>
              {r.hint && <div className="text-[var(--status-warn)]">{r.hint}</div>}
            </div>
          ) : (
            <div className="space-y-1">
              <div className="text-[var(--status-warn)]">{r?.error ?? `无响应（超时 ${r?.timeouts ?? 0} 次）`}</div>
              {r?.hint && <div className="text-[var(--text-tertiary)]">{r.hint}</div>}
            </div>
          )}
        </div>
      ) : null}
    </article>
  );
}

// ---------------------------------------------------------------- 实时流量与延迟折线区

function RealtimeSection({
  ts,
  tsRunning,
  visible,
  aliyunHost,
}: {
  ts: TailscaleStatus | null;
  tsRunning: boolean;
  visible: boolean;
  aliyunHost: string;
}) {
  const [samples, setSamples] = useState<ChartSample[]>(sampleStore.samples);
  const [latOn, setLatOn] = useState<boolean>(() => readStorage(LS_LAT) === "1");
  const [target, setTarget] = useState<string>(() => readStorage(LS_TARGET) ?? "");
  const [showTable, setShowTable] = useState(false);
  const sampling = visible && tsRunning;
  const now = useNow(1000, sampling);

  const targets = useMemo(() => {
    const list: Array<{ value: string; label: string }> = [];
    for (const p of ts?.peers ?? []) {
      const ip = p.ips.find((i) => i.includes("."));
      if (p.online && ip) list.push({ value: ip, label: `${p.shortName}（${ip}）` });
    }
    if (aliyunHost) list.push({ value: aliyunHost, label: `中继公网（${aliyunHost}）` });
    return list;
  }, [ts, aliyunHost]);

  const effectiveTarget = targets.some((t) => t.value === target) ? target : targets[0]?.value ?? "";
  const prevTargetRef = useRef<string>(effectiveTarget);
  const sampleSeqRef = useRef(0);

  useEffect(() => writeStorage(LS_LAT, latOn ? "1" : "0"), [latOn]);
  useEffect(() => {
    if (target) writeStorage(LS_TARGET, target);
  }, [target]);

  // 切换延迟探测目标时清除旧目标延迟点，避免不同目标的延迟曲线连在一起误导判读
  useEffect(() => {
    if (prevTargetRef.current !== effectiveTarget) {
      prevTargetRef.current = effectiveTarget;
      sampleSeqRef.current += 1;
      sampleStore.samples = sampleStore.samples.map((x) => ({ ...x, lat: null }));
      setSamples([...sampleStore.samples]);
    }
  }, [effectiveTarget]);

  const sample = useCallback(async () => {
    const seq = ++sampleSeqRef.current;
    const reqTarget = latOn ? effectiveTarget : null;
    try {
      const s = await api.sampleRealtime(reqTarget);
      if (seq !== sampleSeqRef.current) return;
      setSamples(pushSample({ t: s.tsMs, tx: s.txMbps, rx: s.rxMbps, lat: latOn ? s.latencyMs : null }));
    } catch {
      /* 跳过异常采样点 */
    }
  }, [latOn, effectiveTarget]);

  usePolling(sample, SAMPLE_MS, sampling);

  const effectiveTargetObj = targets.find((t) => t.value === effectiveTarget) ?? targets[0];
  const last = samples[samples.length - 1];
  const fresh = last && now - last.t < 6000;

  return (
    <SettingExpander
      icon={<IconPulse size={18} />}
      title="近 2 分钟流量与延迟"
      description={
        !tsRunning
          ? "Tailscale 未运行，已暂停采样"
          : !visible
            ? "窗口不可见，已暂停采样"
            : `流量口径：全部 Tailnet 网卡增量 · 延迟口径：${latOn ? `当前目标 ${effectiveTargetObj?.label ?? effectiveTarget}` : "未开启实时探测"}（切目标自动清空旧延迟点）`
      }
      defaultOpen
      extra={
        <span className="font-mono text-[12px] text-[var(--text-secondary)] tabular-nums">
          {fresh ? `发 ${formatMbps(last?.tx)} / 收 ${formatMbps(last?.rx)} Mbps` : "待机"}
        </span>
      }
    >
      <div className="chart-card space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <ChartLegend
            items={[
              { key: "tx", value: fresh ? `${formatMbps(last?.tx)} Mbps` : "-" },
              { key: "rx", value: fresh ? `${formatMbps(last?.rx)} Mbps` : "-" },
              ...(latOn ? [{ key: "lat" as const, value: fresh && last?.lat != null ? formatMs(last.lat) : "-" }] : []),
            ]}
          />
          <div className="flex flex-wrap items-center gap-3">
            <ToggleSwitch checked={latOn} onChange={setLatOn} label="实时延迟探测" />
            <select
              value={effectiveTarget}
              onChange={(e) => setTarget(e.target.value)}
              disabled={!latOn}
              className="win-input h-[28px] max-w-[210px] px-2 text-[12px] disabled:opacity-45"
              aria-label="延迟探测目标"
            >
              {targets.map((t) => (
                <option key={t.value} value={t.value}>
                  {t.label}
                </option>
              ))}
            </select>
            <Button size="sm" variant="standard" onClick={() => setShowTable((v) => !v)}>
              {showTable ? "隐藏数据表" : "数据表"}
            </Button>
          </div>
        </div>

        <RealtimeChart samples={samples} windowMs={WINDOW_MS} endTime={sampling ? now : last?.t ?? now} latencyEnabled={latOn} showTable={showTable} />
      </div>
    </SettingExpander>
  );
}
