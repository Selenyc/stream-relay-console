// 通用格式化工具（简体中文）

export function formatBytes(n: number | null | undefined): string {
  if (n == null || !Number.isFinite(n)) return "-";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

export function formatMbps(v: number | null | undefined, digits = 2): string {
  if (v == null || !Number.isFinite(v)) return "-";
  return v >= 100 ? v.toFixed(0) : v.toFixed(digits);
}

export function formatKbpsAsMbps(kbps: number | null | undefined): string {
  if (kbps == null || !Number.isFinite(kbps)) return "-";
  return `${(kbps / 1000).toFixed(kbps % 1000 === 0 ? 0 : 1)} Mbps`;
}

export function formatMs(v: number | null | undefined): string {
  if (v == null || !Number.isFinite(v)) return "-";
  if (v < 1) return "<1 ms";
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(v % 1 === 0 ? 0 : 1)} ms`;
}

export function formatInt(v: number | null | undefined): string {
  if (v == null || !Number.isFinite(v)) return "-";
  return v.toLocaleString("zh-CN");
}

export function formatClock(ms: number | null | undefined): string {
  if (!ms) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const p = (x: number) => String(x).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export function formatDateTime(ms: number | null | undefined): string {
  if (!ms) return "-";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "-";
  const p = (x: number) => String(x).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

/** 把 ISO 时间字符串格式化为本地时间；无法解析时原样返回 */
export function formatIso(iso: string | null | undefined): string {
  if (!iso) return "-";
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return iso;
  return formatDateTime(t);
}

export function formatUptime(seconds: number | null | undefined): string {
  if (seconds == null || !Number.isFinite(seconds)) return "-";
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) return `${d} 天 ${h} 小时`;
  if (h > 0) return `${h} 小时 ${m} 分`;
  return `${m} 分钟`;
}

export function formatBufferSize(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return "-";
  if (bytes >= 1_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

export function relativeTime(ms: number | null | undefined, now = Date.now()): string {
  if (!ms) return "-";
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 5) return "刚刚";
  if (s < 60) return `${s} 秒前`;
  if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
  return formatClock(ms);
}

export function serviceStateText(state: string | undefined): string {
  switch (state) {
    case "running":
      return "运行中";
    case "stopped":
      return "已停止";
    case "start_pending":
      return "正在启动";
    case "stop_pending":
      return "正在停止";
    case "paused":
      return "已暂停";
    case "not_found":
      return "未安装";
    default:
      return "未知";
  }
}

export function startTypeText(t: string | undefined): string {
  switch (t) {
    case "manual":
      return "手动";
    case "auto":
      return "自动";
    case "disabled":
      return "已禁用";
    case "boot":
      return "引导";
    case "system":
      return "系统";
    default:
      return "未知";
  }
}

export function osText(os: string): string {
  switch (os.toLowerCase()) {
    case "android":
      return "Android";
    case "windows":
      return "Windows";
    case "linux":
      return "Linux";
    case "ios":
      return "iOS";
    case "macos":
      return "macOS";
    default:
      return os || "-";
  }
}

export function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(" ");
}
