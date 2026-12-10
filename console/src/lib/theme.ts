// 深色 / 浅色 Fluent 主题持久化与原生标题栏同步
import { useCallback, useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauri } from "../api/tauri.ts";

export type ThemeMode = "dark" | "light";

const STORAGE_KEY = "rsc.theme.v2";

function readInitialTheme(): ThemeMode {
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    /* 忽略存储异常 */
  }
  return "light";
}

export function applyTheme(mode: ThemeMode): void {
  const root = document.documentElement;
  root.dataset.theme = mode;
  root.style.colorScheme = mode;
  if (isTauri()) {
    void getCurrentWindow()
      .setTheme(mode)
      .catch(() => {});
  }
}

export function initTheme(): ThemeMode {
  const mode = readInitialTheme();
  applyTheme(mode);
  return mode;
}

export function useTheme(): [ThemeMode, () => void, (mode: ThemeMode) => void] {
  const [theme, setThemeState] = useState<ThemeMode>(readInitialTheme);

  useEffect(() => {
    applyTheme(theme);
    try {
      localStorage.setItem(STORAGE_KEY, theme);
    } catch {
      /* 忽略存储异常 */
    }
  }, [theme]);

  const setTheme = useCallback((m: ThemeMode) => setThemeState(m), []);
  const toggleTheme = useCallback(() => setThemeState((t) => (t === "dark" ? "light" : "dark")), []);

  return [theme, toggleTheme, setTheme];
}
