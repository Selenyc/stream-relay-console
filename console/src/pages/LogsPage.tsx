import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, errText, type ActiveEngine, type ApolloLogReport, type OsmiumLogReport, type LogLine } from "../api/tauri";
import { EngineSelector } from "../components/EngineSelector";
import { useConfirm, useToast } from "../components/Feedback";
import { IconCopy, IconRefresh, IconSearch, IconShield } from "../components/Icons";
import {
  Button,
  DockButton,
  EmptyHint,
  InfoBar,
  SectionTitle,
  SubRow,
  Tag,
  ToggleSwitch,
} from "../components/ui";
import { useApp } from "../lib/appState";
import { cx, formatBytes, formatDateTime, formatIso } from "../lib/format";
import { useManualRefresh, usePolling } from "../lib/hooks";

const TASK_DESC: Record<string, string> = {
  "RemoteStream-StartOsmium": "停止 Apollo，启动 Tailscale 与 OsmiumSvc",
  "RemoteStream-StartApollo": "停止 Osmium，启动 Tailscale 与 ApolloService",
  "RemoteStream-Stop": "停止 Osmium、Apollo 与 Tailscale，清理归属进程",
  "RemoteStream-RestartTailscale": "重启 Tailscale 清空过期 disco key 缓存",
};

const ACTION_TEXT: Record<string, string> = {
  start: "启动 Apollo",
  "start-osmium": "启动 Osmium",
  "start-apollo": "启动 Apollo",
  stop: "停止远程",
  "restart-tailscale": "重启 Tailscale",
};

export function LogsPage() {
  const { local, refreshLocal, visible, info, activeEngine } = useApp();
  const [selection, setSelection] = useState<ActiveEngine | null>(null);
  const engine = selection ?? activeEngine;
  const isOsmium = engine === "osmium";
  const [includeRaw, setIncludeRaw] = useState(false);
  const logKey = engine + (isOsmium && includeRaw ? "-raw" : "");
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const [taskBusy, setTaskBusy] = useState<"install" | "uninstall" | null>(null);
  const [result, setResult] = useState<{ key: string; log: ApolloLogReport | OsmiumLogReport | null; error: string | null } | null>(null);
  const log = result?.key === logKey ? result.log : null;
  const logError = result?.key === logKey ? result.error : null;
  const osmium = log && "source" in log ? log : null;
  const [query, setQuery] = useState("");
  const [onlyErrors, setOnlyErrors] = useState(false);
  const [autoLog, setAutoLog] = useState(true);
  const [copying, setCopying] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  const stickBottom = useRef(true);

  const loadLog = useCallback(async () => {
    try {
      const log = isOsmium ? await api.getOsmiumLog(150, includeRaw) : await api.getApolloLog();
      setResult({ key: logKey, log, error: null });
    } catch (e) {
      setResult({ key: logKey, log: null, error: errText(e) });
    }
  }, [isOsmium, includeRaw, logKey]);
  const logPoll = usePolling(loadLog, autoLog ? 5000 : 0, visible);
  const [manualLog, manualLogBusy] = useManualRefresh(logPoll.refresh);
  const previousKey = useRef(logKey);
  useEffect(() => {
    if (previousKey.current === logKey) return;
    previousKey.current = logKey;
    stickBottom.current = true;
    void logPoll.refresh();
  }, [logKey, logPoll.refresh]);

  const tasks = local?.tasks ?? [];
  const ready = !!local?.tasksReady;
  const registeredCount = tasks.filter((t) => t.registered).length;

  const doTasks = async (install: boolean) => {
    const ok = await confirm(install ? {
      title: "注册免 UAC 计划任务？",
      body: "仅管理员保护的 Program Files 部署可以注册这 4 个任务。通过目录权限检查后，Windows 会请求一次 UAC。",
      confirmText: "注册",
    } : {
      title: "卸载免 UAC 计划任务？",
      body: "将删除 4 个 RemoteStream-* 计划任务（需要确认 1 次 UAC）。卸载后需要重新注册才能执行服务启停动作。",
      confirmText: "卸载",
      danger: true,
    });
    if (!ok) return;
    setTaskBusy(install ? "install" : "uninstall");
    try {
      const r = install ? await api.installTasks() : await api.uninstallTasks();
      if (r.ok) toast.push("success", install ? "免 UAC 计划任务已注册" : "计划任务已卸载", r.message);
      else if (r.cancelled) toast.push("warn", "已取消 UAC 授权", r.message);
      else toast.push("error", install ? "安装失败" : "卸载失败", r.message);
    } catch (e) {
      toast.push("error", "执行失败", errText(e));
    } finally {
      setTaskBusy(null);
      await refreshLocal();
    }
  };

  const copySummary = async () => {
    setCopying(true);
    try {
      const text = await api.copyDiagnosticSummary();
      toast.push("success", "脱敏诊断摘要已复制", `共 ${text.split(/\r?\n/).length} 行。摘要按当前控制引擎生成，已自动脱敏。`);
    } catch (e) {
      toast.push("error", "复制失败", errText(e));
    } finally {
      setCopying(false);
    }
  };

  const lines = useMemo(() => {
    const all = log?.lines ?? [];
    const q = query.trim().toLowerCase();
    return all.filter((l) => (!onlyErrors || l.level === "error" || l.highlight === "error") && (!q || l.text.toLowerCase().includes(q) || (l.ts ?? "").includes(q)));
  }, [log, query, onlyErrors]);

  useEffect(() => {
    const el = listRef.current;
    if (el && stickBottom.current) el.scrollTop = el.scrollHeight;
  }, [lines]);

  const last = local?.lastAction;
  const taskList = Object.keys(TASK_DESC).map((name) => tasks.find((t) => t.name === name) ?? { name, registered: null });

  return (
    <div>
      {dialog}

      <header className="page-heading">
        <div className="heading-identity">
          <Tag tone={ready ? "good" : registeredCount > 0 ? "warn" : "muted"}>{local ? (ready ? "4/4 已就绪" : `已注册 ${registeredCount}/4`) : "检测中"}</Tag>
          <h1>日志与诊断</h1>
        </div>
      </header>
      <section className="hero-shell" aria-label="免 UAC 快捷授权">
        <div className="summary-row">
          <div><h2 className="card-title">免 UAC 白名单计划任务</h2><p className="card-sub">RunLevel=Highest · 无定时或开机触发器</p></div>
        </div>
        <div className="hero-dock" role="group" aria-label="诊断与授权快捷操作">
          <DockButton icon={<IconCopy size={14} />} loading={copying} onClick={() => void copySummary()}>复制脱敏诊断摘要</DockButton>
          <DockButton icon={<IconShield size={14} />} loading={taskBusy === "install"} disabled={!!taskBusy} onClick={() => void doTasks(true)}>{ready ? "重新注册计划任务" : "注册计划任务"}</DockButton>
          <DockButton className="danger" loading={taskBusy === "uninstall"} disabled={!!taskBusy || (!ready && !registeredCount)} onClick={() => void doTasks(false)}>卸载任务</DockButton>
        </div>
      </section>

      <section className="mt-3" aria-label="计划任务状态">
        <div className="tasks-grid">
          {taskList.map((t) => (
            <div key={t.name} className="card task-tile">
              <div><div className="text-[12.5px] font-semibold">{t.name}</div><div className="card-sub">{TASK_DESC[t.name]}</div></div>
              <Tag tone={local ? (t.registered ? "good" : "warn") : "muted"}>
                {local ? (t.registered === null ? "查询失败" : t.registered ? "已注册" : "未注册") : "检测中"}
              </Tag>
            </div>
          ))}
        </div>
        {last && (
          <SubRow
            label={
              <span className="inline-flex items-center gap-2">
                <span>最近执行回执</span>
                <Tag tone={last.status === "ok" ? "good" : last.status === "running" ? "info" : "bad"}>
                  {ACTION_TEXT[last.action] ?? last.action} · {last.status === "ok" ? "成功" : last.status === "running" ? "执行中" : "失败"}
                </Tag>
              </span>
            }
            description={last.message || undefined}
          >
            <span className="font-mono text-[12px] text-[var(--text-tertiary)]">{formatIso(last.startedAt)}</span>
          </SubRow>
        )}
      </section>

      {!ready && (
        <InfoBar tone="info" title="免 UAC 计划任务" className="mt-3">
          便携目录（普通用户可写）中的动作脚本可被改写，因此未部署到受保护的 Program Files 子目录时，服务启停动作会被拒绝。
          请让管理员把完整目录部署到受保护的 Program Files 子目录后再注册免 UAC 任务。
        </InfoBar>
      )}

      <SectionTitle extra={<EngineSelector value={engine} onChange={setSelection} logs />}>实时日志阅读器</SectionTitle>
      <section className="log-box">
        {/* 顶部工具栏 */}
        <div className="log-toolbar border-b border-[var(--border-divider)] pb-3 font-sans">
          <div className="relative min-w-[240px] flex-1">
            <IconSearch size={14} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[var(--text-tertiary)]" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={isOsmium ? "筛选关键字，如 signaling、Direct、encoder" : "筛选关键字，如 bitrate、CLIENT、Error、Virtual"}
              aria-label="筛选日志关键字"
              className="win-input h-[32px] w-full pl-8 pr-3 text-[12.5px]"
            />
          </div>

          <div className="flex flex-wrap items-center gap-4">
            {isOsmium && <ToggleSwitch checked={includeRaw} onChange={setIncludeRaw} label="显示高频 [diag] 行" />}
            <ToggleSwitch checked={onlyErrors} onChange={setOnlyErrors} label="仅看错误" />
            <ToggleSwitch checked={autoLog} onChange={setAutoLog} label="5 秒刷新" />
            <Button size="sm" variant="standard" icon={<IconRefresh size={13} />} loading={manualLogBusy} onClick={() => void manualLog()}>
              刷新
            </Button>
          </div>
        </div>

        {/* 日志主体 */}
        {logError || log?.error ? (
          <div className="p-4">
            <InfoBar tone="bad" title="日志读取失败">
              {logError ?? log?.error}
            </InfoBar>
          </div>
        ) : (
          <div
            ref={listRef}
            onScroll={(e) => {
              const el = e.currentTarget;
              stickBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
            }}
            className="select-text h-[360px] overflow-auto py-2.5"
          >
            {lines.length === 0 ? (
              <EmptyHint>{log ? "没有匹配的日志行" : isOsmium ? "正在读取 Osmium 日志…" : "正在读取 sunshine.log…"}</EmptyHint>
            ) : (
              lines.map((l, i) => <LogRow key={`${l.ts ?? "c"}-${i}`} line={l} query={query.trim()} />)
            )}
          </div>
        )}

        {/* 底部元信息状态栏 */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border-divider)] pt-2 text-[12px] text-[var(--text-tertiary)]">
          <span>
            {log ? (
              <>展示 {lines.length} / {log.lines.length} 条 · {osmium
                ? <>{osmium.source === "service" ? "服务" : osmium.source === "ui" ? "桌面" : "无"}来源 · {includeRaw ? "已显示高频原始行" : "已过滤高频行 " + osmium.filteredDiagCount}</>
                : <>已过滤色彩刷屏 {"filteredNoise" in log ? log.filteredNoise : 0} 行</>}
                {" · "}{formatBytes(log.sizeBytes)} · 更新于 {formatDateTime(log.modifiedMs)}
              </>
            ) : isOsmium ? "Osmium 最近 150 条（UTF-8）" : "sunshine.log 最近 150 条（自动识别 UTF-8 / GBK）"}
          </span>
          <span className="truncate font-mono" title={log?.path ?? undefined}>
            只读共享打开 {isOsmium ? osmium?.path ?? "Osmium-*.log" : log?.path ?? info?.apolloLogPath ?? "sunshine.log"}
          </span>
        </div>
      </section>
    </div>
  );
}

const hlStyle: Record<string, { bg: string; border: string }> = {
  error: { bg: "var(--status-bad-bg)", border: "var(--status-bad)" },
  warning: { bg: "var(--status-warn-bg)", border: "var(--status-warn)" },
  connect: { bg: "var(--status-good-bg)", border: "var(--status-good)" },
  bitrate: { bg: "var(--status-info-bg)", border: "var(--status-info)" },
  virtual: { bg: "var(--status-info-bg)", border: "var(--accent)" },
};

const levelColor: Record<string, string> = {
  error: "var(--status-bad)",
  fatal: "var(--status-bad)",
  warning: "var(--status-warn)",
  info: "var(--text-tertiary)",
};

function LogRow({ line, query }: { line: LogLine; query: string }) {
  const hl = line.highlight ? hlStyle[line.highlight] : null;
  return (
    <div
      className={cx("flex gap-2.5 rounded-[3px] border-l-2 px-2 py-[1.5px]", !hl && "border-l-transparent hover:bg-[var(--bg-subtle-hover)]")}
      style={hl ? { backgroundColor: hl.bg, borderLeftColor: hl.border } : undefined}
    >
      <span className="w-[80px] shrink-0 text-[var(--text-tertiary)] tabular-nums" title={line.ts ?? undefined}>{line.ts ? line.ts.slice(11, 23) : ""}</span>
      <span
        className="w-[46px] shrink-0 uppercase"
        style={{ color: levelColor[line.level] ?? "var(--text-tertiary)" }}
      >
        {line.level === "cont" ? "" : line.level}
      </span>
      <span
        className={cx(
          "min-w-0 whitespace-pre-wrap break-all",
          line.highlight ? "text-[var(--text-primary)]" : line.level === "cont" ? "text-[var(--text-tertiary)]" : "text-[var(--text-secondary)]",
        )}
      >
        <Highlighted text={line.text} query={query} />
      </span>
    </div>
  );
}

function Highlighted({ text, query }: { text: string; query: string }) {
  if (!query) return <>{text}</>;
  const lower = text.toLowerCase();
  const q = query.toLowerCase();
  const parts: ReactNode[] = [];
  let i = 0;
  let k = 0;
  while (i < text.length) {
    const j = lower.indexOf(q, i);
    if (j < 0) {
      parts.push(text.slice(i));
      break;
    }
    if (j > i) parts.push(text.slice(i, j));
    parts.push(
      <mark key={k++} className="rounded-[2px] px-0.5 text-[var(--on-accent)]" style={{ backgroundColor: "var(--accent)" }}>
        {text.slice(j, j + q.length)}
      </mark>,
    );
    i = j + q.length;
  }
  return <>{parts}</>;
}
