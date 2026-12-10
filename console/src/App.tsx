import { useEffect, useRef, useState, Fragment, type ReactNode } from "react";
import { IconCloud, IconMonitor, IconLogs, IconMoon, IconShield, IconSun } from "./components/Icons";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { errText, isTauri } from "./api/tauri";
import { useToast } from "./components/Feedback";
import { useApp } from "./lib/appState";
import { useTheme } from "./lib/theme";
import { AliyunPage } from "./pages/AliyunPage";
import { LogsPage } from "./pages/LogsPage";
import { OverviewPage } from "./pages/OverviewPage";

type PageKey = "overview" | "aliyun" | "logs";

const PAGES: Array<{ key: PageKey; label: string; icon: ReactNode }> = [
  { key: "overview", label: "主机 · 总览", icon: <IconMonitor size={16} /> },
  { key: "aliyun", label: "云端中继", icon: <IconCloud size={16} /> },
  { key: "logs", label: "日志与诊断", icon: <IconLogs size={16} /> },
];

function TitleBar() {
  const [maximized, setMaximized] = useState(false);
  const toast = useToast();
  const { info } = useApp();
  useEffect(() => {
    if (!isTauri()) return;
    let mounted = true;
    const sync = () => {
      void getCurrentWindow().isMaximized().then(value => {
        if (mounted) setMaximized(value);
      }).catch(() => {});
    };
    sync();
    window.addEventListener("resize", sync);
    return () => { mounted = false; window.removeEventListener("resize", sync); };
  }, []);

  const control = async (action: "minimize" | "toggleMaximize" | "close") => {
    if (!isTauri()) return;
    try {
      await getCurrentWindow()[action]();
    } catch (error) {
      toast.push("error", "窗口操作失败", errText(error));
    }
  };
  return (
    <header className="titlebar">
      <div
        className="titlebar-brand"
        data-tauri-drag-region
        onDoubleClick={() => void control("toggleMaximize")}
        title={info ? `远程串流控制台 v${info.version}` : "远程串流控制台"}
      >
        <img src="/app-icon.png" width="18" height="18" alt="" draggable={false} className="pointer-events-none" />
        <span data-tauri-drag-region>远程串流控制台</span>
      </div>
      <div className="titlebar-drag" data-tauri-drag-region onDoubleClick={() => void control("toggleMaximize")} />
      <button type="button" aria-label="最小化" title="最小化" onClick={() => void control("minimize")}>─</button>
      <button type="button" aria-label={maximized ? "还原" : "最大化"} title={maximized ? "还原" : "最大化"} onClick={() => void control("toggleMaximize")}>{maximized ? "❐" : "□"}</button>
      <button type="button" className="window-close" aria-label="关闭到托盘" title="关闭到托盘" onClick={() => void control("close")}>✕</button>
    </header>
  );
}

export default function App() {
  const [page, setPage] = useState<PageKey>("overview");
  const [theme, toggleTheme] = useTheme();
  const { local } = useApp();
  const uacReady = !!local?.tasksReady;
  const scrollRef = useRef<HTMLDivElement>(null);

  const engines = local?.services.filter(s => s.name === "OsmiumSvc" || s.name === "ApolloService") ?? [];
  const tsSvc = local?.services.find(s => s.name === "Tailscale");
  const engineUp = engines.some(s => s.state === "running");
  const tsUp = tsSvc?.state === "running";
  const anyUnknown = engines.some(s => s.state === "unknown") || tsSvc?.state === "unknown";
  const allUp = engineUp && tsUp;
  const partial = engineUp !== tsUp;

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: 0 });
  }, [page]);

  const tone = allUp ? "good" : partial || anyUnknown ? "warn" : local ? "bad" : "muted";
  const serviceLabel = allUp ? "本机服务运行中" : partial ? "部分服务运行" : anyUnknown ? "服务状态未知" : local ? "本机服务已停止" : "正在检测服务…";
  return (
    <div className="app-body">
      <TitleBar />
      <aside className="sidebar">
        <nav className="nav" aria-label="主导航">
          {PAGES.map(({ key, label, icon }) => (
            <Fragment key={key}>
              {key !== "logs" && <div className="nav-group">{key === "overview" ? "本机与控制" : "网络与诊断"}</div>}
              <button
                type="button"
                onClick={() => setPage(key)}
                aria-current={page === key ? "page" : undefined}
                className={page === key ? "nav-item active" : "nav-item"}
              >
                <span className="nav-ico" aria-hidden="true">{icon}</span>
                {label}
              </button>
            </Fragment>
          ))}
        </nav>

        <div className="sidebar-footer">
          <div className="side-row" title="串流引擎与 Tailscale"><span className={"dot " + tone} />{serviceLabel}</div>
          <button type="button" className="side-row" onClick={() => setPage("logs")} title="查看免 UAC 计划任务">
            <IconShield size={15} />免 UAC 计划任务<span className="side-note">{local ? (uacReady ? "已就绪" : "未注册") : "检测中"}</span>
          </button>
          <button type="button" className="side-row" onClick={toggleTheme} aria-pressed={theme === "dark"} aria-label="深色模式">
            {theme === "light" ? <IconSun size={15} /> : <IconMoon size={15} />}{theme === "light" ? "浅色模式" : "深色模式"}
          </button>
        </div>
      </aside>

      <main ref={scrollRef} className="main">
        <div key={page} className="win-enter">
          {page === "overview" && <OverviewPage onGoLogs={() => setPage("logs")} onGoAliyun={() => setPage("aliyun")} />}
          {page === "aliyun" && <AliyunPage />}
          {page === "logs" && <LogsPage />}
        </div>
      </main>
    </div>
  );
}
