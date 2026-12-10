// 全局应用状态：应用信息、本机状态轮询、白名单动作执行（窗口按钮与托盘菜单共享忙碌态与结果提示）
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import {
  api,
  errText,
  EVENTS,
  onEvent,
  type ActiveEngine,
  type ActionOutcome,
  type ActionStartedPayload,
  type AppInfo,
  type LocalActionName,
  type LocalStatus,
} from "../api/tauri";
import { useToast } from "../components/Feedback";
import { usePolling, useWindowVisible } from "./hooks";

interface AppState {
  info: AppInfo | null;
  activeEngine: ActiveEngine;
  engineSaving: boolean;
  setActiveEngine: (engine: ActiveEngine) => Promise<void>;
  local: LocalStatus | null;
  localError: string | null;
  localBusy: boolean;
  refreshLocal: () => Promise<void>;
  actionBusy: LocalActionName | null;
  runAction: (action: LocalActionName) => Promise<ActionOutcome | null>;
  visible: boolean;
  /** 每次本机动作完成后递增，供页面触发刷新 */
  actionEpoch: number;
}

const Ctx = createContext<AppState | null>(null);

export function useApp(): AppState {
  const v = useContext(Ctx);
  if (!v) throw new Error("useApp 必须在 AppStateProvider 内使用");
  return v;
}

function outcomeToast(push: ReturnType<typeof useToast>["push"], o: ActionOutcome) {
  // 未部署到受保护目录时动作被直接拒绝，不展示“UAC 提权”这种误导性的执行方式
  if (o.status === "unprotected") {
    push("error", `${o.label}：未部署到受保护目录`, o.message);
    return;
  }
  const via = o.via === "task" ? "免 UAC 计划任务" : o.via === "uac" ? "UAC 提权" : "";
  const secs = o.elapsedMs ? `${(o.elapsedMs / 1000).toFixed(1)} 秒` : "";
  const meta = [via, secs].filter(Boolean).join(" · ");
  const detail = [meta, o.message].filter(Boolean).join("\n");
  if (o.ok) push("success", `${o.label} 完成`, detail);
  else if (o.status === "cancelled" || o.status === "busy") push("warn", `${o.label}：${o.status === "busy" ? "正在执行中" : "已取消"}`, o.message);
  else if (o.status === "timeout") push("warn", `${o.label}：等待回执超时`, detail);
  else push("error", `${o.label} 失败`, detail);
}

export function AppStateProvider({ children }: { children: ReactNode }) {
  const toast = useToast();
  const visible = useWindowVisible();
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [local, setLocal] = useState<LocalStatus | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState<LocalActionName | null>(null);
  const [actionEpoch, setActionEpoch] = useState(0);
  const [engineSaving, setEngineSaving] = useState(false);
  const engineSavingRef = useRef(false);
  const toastRef = useRef(toast.push);
  toastRef.current = toast.push;

  useEffect(() => {
    let current = true;
    api
      .getAppInfo()
      .then((i) => {
        if (!current) return;
        setInfo(i);
        if (i.configWarnings.length) toastRef.current("warn", "配置文件提示", i.configWarnings.join("\n"));
      })
      .catch((e) => { if (current) setLocalError(errText(e)); });
    return () => { current = false; };
  }, []);

  const localSeqRef = useRef(0);
  const loadLocal = useCallback(async () => {
    const seq = ++localSeqRef.current;
    try {
      const next = await api.getLocalStatus();
      if (seq !== localSeqRef.current) return;
      setLocal(next);
      setLocalError(null);
    } catch (e) {
      if (seq !== localSeqRef.current) return;
      setLocalError(errText(e));
    }
  }, []);

  // 窗口可见时每 5 秒刷新本机状态；缩入托盘自动停采
  const { refresh, busy } = usePolling(loadLocal, 5000, visible);

  // 托盘或窗口触发的动作都会广播开始/结果事件
  useEffect(() => {
    const unsubs: Array<() => void> = [];
    let disposed = false;
    const keep = (p: Promise<() => void>) =>
      p
        .then((u) => (disposed ? u() : unsubs.push(u)))
        .catch(() => {});
    keep(
      onEvent<ActionStartedPayload>(EVENTS.actionStarted, (p) => {
        setActionBusy(p.action);
        if (p.source === "tray") toastRef.current("info", `托盘：正在执行「${p.label}」…`);
      }),
    );
    keep(
      onEvent<ActionOutcome>(EVENTS.actionResult, (o) => {
        setActionBusy(null);
        setActionEpoch((n) => n + 1);
        outcomeToast(toastRef.current, o);
        void refresh();
      }),
    );
    return () => {
      disposed = true;
      unsubs.forEach((u) => u());
    };
  }, [refresh]);

  const runAction = useCallback(async (action: LocalActionName) => {
    setActionBusy(action);
    try {
      // 结果提示由 action-result 事件统一处理（托盘与窗口共用）
      return await api.runLocalAction(action);
    } catch (e) {
      toastRef.current("error", "动作执行失败", errText(e));
      return null;
    } finally {
      setActionBusy(null);
    }
  }, []);

  const setActiveEngine = useCallback(async (engine: ActiveEngine) => {
    if (!info || info.activeEngine === engine || engineSavingRef.current) return;
    engineSavingRef.current = true;
    setEngineSaving(true);
    try {
      const saved = await api.setActiveEngine(engine);
      setInfo((prev) => prev && { ...prev, activeEngine: saved });
    } catch (e) {
      // 写回与托盘刷新先后执行，失败时从后端重新同步当前配置。
      toastRef.current("error", "切换引擎时出错", errText(e));
      const current = await api.getAppInfo().catch(() => null);
      if (current) setInfo(current);
    } finally {
      engineSavingRef.current = false;
      setEngineSaving(false);
    }
  }, [info]);

  const value: AppState = {
    activeEngine: info?.activeEngine ?? "osmium",
    engineSaving,
    setActiveEngine,
    info,
    local,
    localError,
    localBusy: busy,
    refreshLocal: refresh,
    actionBusy,
    runAction,
    visible,
    actionEpoch,
  };
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
