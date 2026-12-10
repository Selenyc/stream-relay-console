import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { EVENTS, isTauri, onEvent } from "../api/tauri";

/**
 * 主窗口是否对用户可见：综合 document.visibilityState、后端隐藏/显示事件、
 * 以及窗口 isVisible / isMinimized 查询。缩入托盘或最小化时返回 false，用于暂停一切采样。
 */
export function useWindowVisible(): boolean {
  const [visible, setVisible] = useState<boolean>(() => document.visibilityState === "visible");

  useEffect(() => {
    let disposed = false;
    const unlisten: Array<() => void> = [];

    const recheck = async () => {
      if (document.visibilityState !== "visible") {
        if (!disposed) setVisible(false);
        return;
      }
      if (!isTauri()) {
        if (!disposed) setVisible(true);
        return;
      }
      try {
        const win = getCurrentWindow();
        const [v, m] = await Promise.all([win.isVisible(), win.isMinimized()]);
        if (!disposed) setVisible(v && !m);
      } catch {
        if (!disposed) setVisible(document.visibilityState === "visible");
      }
    };

    // 仅在页面可见时低频兜底检测最小化；窗口隐藏/缩入托盘后停止定时空转
    let timer: number | null = null;
    const syncTimer = () => {
      const shouldPoll = document.visibilityState === "visible";
      if (shouldPoll && timer === null) {
        timer = window.setInterval(() => void recheck(), 2000);
      } else if (!shouldPoll && timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };

    const onVis = () => {
      syncTimer();
      void recheck();
    };
    document.addEventListener("visibilitychange", onVis);
    window.addEventListener("focus", onVis);

    void onEvent<boolean>(EVENTS.visibility, (v) => {
      if (!disposed) setVisible(v);
      syncTimer();
      if (v) void recheck();
    })
      .then((u) => (disposed ? u() : unlisten.push(u)))
      .catch(() => {});

    if (isTauri()) {
      const win = getCurrentWindow();
      void win
        .onResized(() => void recheck())
        .then((u) => (disposed ? u() : unlisten.push(u)))
        .catch(() => {});
    }

    syncTimer();
    void recheck();

    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", onVis);
      window.removeEventListener("focus", onVis);
      if (timer !== null) window.clearInterval(timer);
      unlisten.forEach((u) => u());
    };
  }, []);

  return visible;
}

/**
 * 条件轮询：enabled 为 true 时立即执行一次，然后每 intervalMs 执行；
 * 上一次未完成时不并发重叠，但手动/动作触发的刷新会合并排队，确保结束后至少补跑一轮最新采集。
 */
export function usePolling(fn: () => Promise<void>, intervalMs: number, enabled: boolean) {
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const running = useRef<Promise<void> | null>(null);
  const queued = useRef(false);
  const disposed = useRef(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    disposed.current = false;
    return () => {
      disposed.current = true;
    };
  }, []);

  const runLoop = useCallback(async (queueIfBusy: boolean) => {
    if (running.current) {
      if (queueIfBusy) queued.current = true;
      return running.current;
    }
    if (!disposed.current) setBusy(true);
    running.current = Promise.resolve().then(async () => {
      try {
        while (!disposed.current) {
          await fnRef.current();
          if (!queued.current) break;
          queued.current = false;
        }
      } finally {
        queued.current = false;
        running.current = null;
        if (!disposed.current) setBusy(false);
      }
    });
    return running.current;
  }, []);

  const refresh = useCallback(() => runLoop(true), [runLoop]);
  const scheduledTick = useCallback(() => runLoop(false), [runLoop]);

  useEffect(() => {
    if (!enabled) return;
    void scheduledTick();
    if (intervalMs <= 0) return;
    const t = window.setInterval(() => void scheduledTick(), intervalMs);
    return () => window.clearInterval(t);
  }, [enabled, intervalMs, scheduledTick]);

  return { refresh, busy };
}

/** 每秒刷新一次的“当前时间”，用于相对时间显示。 */
export function useNow(intervalMs = 1000, enabled = true): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!enabled) return;
    const t = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(t);
  }, [intervalMs, enabled]);
  return now;
}

/** 手动刷新包装：只在用户点击触发时显示加载态，后台轮询不闪烁。 */
export function useManualRefresh(fn: () => Promise<void>): [() => Promise<void>, boolean] {
  const [busy, setBusy] = useState(false);
  const run = useCallback(async () => {
    setBusy(true);
    try {
      await fn();
    } finally {
      setBusy(false);
    }
  }, [fn]);
  return [run, busy];
}
