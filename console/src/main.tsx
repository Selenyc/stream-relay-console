import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { ToastProvider } from "./components/Feedback";
import { AppStateProvider } from "./lib/appState";
import { initTheme } from "./lib/theme";
import "./index.css";

// 挂载前即同步深浅主题，避免首帧闪烁
initTheme();

// 禁用 WebView 默认右键菜单（输入框与日志区除外），贴近原生 Windows 11 桌面应用
document.addEventListener("contextmenu", (e) => {
  const t = e.target as HTMLElement | null;
  if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.closest("pre") || t.closest(".select-text"))) return;
  e.preventDefault();
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ToastProvider>
      <AppStateProvider>
        <App />
      </AppStateProvider>
    </ToastProvider>
  </StrictMode>,
);
