import type { ApolloLogReport, PortInfo, ServiceInfo, TailscaleStatus } from "../api/tauri";
import type { Tone } from "../components/ui";

export interface GlobalState {
  label: string;
  tone: Tone;
  desc: string;
}

export function computeGlobal(
  apollo?: ServiceInfo,
  ts?: ServiceInfo,
  log?: ApolloLogReport | null,
  tsStatus?: TailscaleStatus | null,
  ports?: PortInfo[] | null,
): GlobalState {
  if (!apollo || !ts) return { label: "正在检测本机状态", tone: "muted", desc: "正在查询 ApolloService 与 Tailscale 服务状态…" };
  const aUnknown = apollo.state === "unknown";
  const tUnknown = ts.state === "unknown";
  const aRun = apollo.state === "running";
  const tRun = ts.state === "running";
  if (aUnknown && tUnknown)
    return { label: "本机状态查询失败", tone: "warn", desc: "无法读取 ApolloService 与 Tailscale 服务状态，请稍后刷新或查看诊断日志。" };
  if (aUnknown || tUnknown)
    return {
      label: "服务状态未完全确认",
      tone: "warn",
      desc: `${aUnknown ? "ApolloService" : "Tailscale"} 状态查询失败，无法确认当前是否已停止。`,
    };
  if ([apollo, ts].some((service) => service.state.endsWith("pending") || service.state === "paused"))
    return { label: "服务尚未就绪", tone: "warn", desc: "请查看服务状态，待状态稳定后刷新。" };
  if (!aRun && !tRun) return { label: "远程串流已停止", tone: "bad", desc: "Apollo 与 Tailscale 均为手动按需模式，需要远程时一键启动即可。" };
  if (aRun !== tRun)
    return {
      label: "部分服务运行中",
      tone: "warn",
      desc: `${aRun ? "Apollo 运行中，Tailscale 未启动" : "Tailscale 运行中，Apollo 未启动"}，点击「启动远程」自动补齐。`,
    };

  const backendState = tsStatus?.backendState?.trim() ?? "";
  if (tsStatus && (!tsStatus.available || backendState !== "Running")) {
    if (backendState === "NeedsLogin") {
      return { label: "Tailscale 待登录", tone: "warn", desc: "Tailscale 服务已启动但尚未完成登录授权，请先登录后再连接远程串流。" };
    }
    return {
      label: "Tailscale 组网未就绪",
      tone: "warn",
      desc: tsStatus.error
        ? `Tailscale 状态异常：${tsStatus.error}`
        : `Tailscale 当前状态为 ${backendState || "未知"}，尚未进入 Running 组网状态。`,
    };
  }

  if (!ports?.length) return { label: "Apollo 端口待确认", tone: "warn", desc: "尚未取得端口监听状态，请刷新后确认。" };
  if (ports.some((p) => !p.listening)) {
    return {
      label: "Apollo 端口未全部监听",
      tone: "warn",
      desc: "ApolloService 与 Tailscale 服务已运行，但串流端口尚未就绪监听，请稍候或检查 Apollo 日志。",
    };
  }

  const connected = !!log?.summary.connected;
  const activePeers = (tsStatus?.peers ?? []).filter((p) => p.online && p.active && !p.isRelayNode);
  const derp = activePeers.find((p) => p.path.kind === "derp");
  if (connected && derp)
    return { label: "串流路径已降级", tone: "warn", desc: `${derp.shortName} 当前退回${derp.path.label}，可点击「重启 Tailscale」恢复云端中继。` };
  if (connected) {
    const p = activePeers[0];
    return { label: "正在远程串流", tone: "good", desc: p ? `${p.shortName} 已连接 · ${p.path.label}` : "客户端已连接串流" };
  }
  if (!tsStatus) {
    return { label: "正在核验组网状态", tone: "muted", desc: "本机服务已启动，正在等待 Tailscale 组网状态返回…" };
  }
  return { label: "远程串流已就绪", tone: "good", desc: "本机串流端口与 Tailscale 组网均已就绪，手机打开 Artemis 即可连接。" };
}
