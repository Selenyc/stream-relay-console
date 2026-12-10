import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, errText, type AliyunActionResult, type AliyunInspect, type AliyunOp } from "../api/tauri";
import { useConfirm, useToast } from "../components/Feedback";
import { IconPlay, IconRefresh, IconSliders, IconStop } from "../components/Icons";
import {
  Button,
  DockButton,
  EmptyHint,
  InfoBar,
  Kpi,
  ProgressBar,
  SectionTitle,
  SubRow,
  Tag,
  ToggleSwitch,
  type Tone,
} from "../components/ui";
import { useApp } from "../lib/appState";
import { formatBufferSize, formatInt, formatMbps, formatUptime, relativeTime } from "../lib/format";
import { useNow, usePolling } from "../lib/hooks";

const opConfirm = (op: AliyunOp, host: string, port: number): { title: string; body: ReactNode; confirmText: string; danger?: boolean } => {
  const endpoint = host ? `${host}:${port}` : "未配置的中继地址";
  switch (op) {
    case "StartRelay":
      return {
        title: "启动云端中继？",
        body: (
          <>
            将在 <code className="text-[var(--text-primary)]">{host || "中继主机"}</code> 上执行{" "}
            <code className="text-[var(--text-primary)]">systemctl start tailscaled</code>，并确保
            <code className="text-[var(--text-primary)]"> --relay-server-port={port}</code> 与静态端点{" "}
            <code className="text-[var(--text-primary)]">{endpoint}</code>。脚本只涉及 systemd / tailscale / sysctl，不触碰 Web 服务、数据库与防火墙。
          </>
        ),
        confirmText: "启动中继",
      };
    case "StopRelay":
      return {
        title: "停止云端中继？",
        body: (
          <>
            将清除 Peer Relay 配置并停止 <code className="text-[var(--text-primary)]">tailscaled</code>。停止后外网串流会退回海外 DERP（约 150 ms+），
            经中继串流的设备会断线；该主机上所有走 Tailscale 的连接（含你可能正通过它访问的其他服务或 SSH 会话）也会一起断开。
          </>
        ),
        confirmText: "停止中继",
        danger: true,
      };
    case "RestartRelay":
      return {
        title: "重启云端中继？",
        body: (
          <>
            将执行 <code className="text-[var(--text-primary)]">systemctl restart tailscaled</code> 并重新确认中继端口与静态端点，经中继的连接会短暂中断数秒。
          </>
        ),
        confirmText: "重启中继",
        danger: true,
      };
    case "ApplyUdpTuning":
      return {
        title: "应用 UDP 缓冲优化（7.5 MB）？",
        body: (
          <>
            写入 <code className="text-[var(--text-primary)]">/etc/sysctl.d/99-tailscale-relay-udp.conf</code>（rmem_max / wmem_max = 7500000，
            rmem_default / wmem_default = 1048576）并立即生效，重启持久保留。写入前会先保存并回读校验 4 个参数的当前实测值作为原值基线，供恢复时精确还原。
            目标文件已存在且不带本工具归属标记时，会直接报错拒绝覆盖他人配置。
          </>
        ),
        confirmText: "应用优化",
      };
    case "RevertUdpTuning":
      return {
        title: "按原值基线恢复 UDP 缓冲？",
        body: (
          <>
            删除本工具写入的调优文件，并按首次应用前保存的原值基线还原 rmem/wmem 的 max 与 default。
            缺少有效基线、或目标文件不带本工具归属标记时，会直接报错，不删除任何文件、也不写回默认缓冲值。20 Mbps 以上动态画面突发丢包风险会升高。
          </>
        ),
        confirmText: "恢复原值",
        danger: true,
      };
  }
};

const lastInspectStore: { value: AliyunInspect | null } = { value: null };

export function AliyunPage() {
  const { visible, info } = useApp();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const [data, setData] = useState<AliyunInspect | null>(lastInspectStore.value);
  const [error, setError] = useState<string | null>(null);
  const [auto, setAuto] = useState(false);
  const [opBusy, setOpBusy] = useState<AliyunOp | null>(null);
  const [lastOp, setLastOp] = useState<AliyunActionResult | null>(null);
  const now = useNow(1000, visible);

  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, []);
  const inspect = useCallback(async () => {
    const current = generation.current;
    try {
      const r = await api.aliyunInspect();
      if (current !== generation.current) return;
      lastInspectStore.value = r;
      setData(r);
      setError(r.ok ? null : r.error ?? "采集失败");
    } catch (e) {
      if (current === generation.current) setError(errText(e));
    }
  }, []);
  const { refresh, busy } = usePolling(inspect, auto ? 10_000 : 0, visible);

  const runOp = async (op: AliyunOp) => {
    const ok = await confirm(opConfirm(op, info?.aliyunHost ?? "", info?.relayPort ?? 40000));
    if (!ok) return;
    setOpBusy(op);
    try {
      const r = await api.aliyunAction(op);
      setLastOp(r);
      if (r.ok) toast.push("success", `${r.label} 完成`, `${r.message}（${(r.elapsedMs / 1000).toFixed(1)} 秒）`);
      else toast.push("error", `${r.label} 失败`, r.message);
    } catch (e) {
      toast.push("error", "中继操作失败", errText(e));
    } finally {
      setOpBusy(null);
      await refresh();
    }
  };

  const d = data;
  const host = info?.aliyunHost || "";
  const relayPort = info?.relayPort ?? 40000;
  const relayTone: Tone = !d?.ok ? "muted" : d.svcActive === "active" && d.udpListening && d.relayConfigured ? "good" : d.svcActive === "active" ? "warn" : "bad";
  const relayLabel = !d?.ok ? "等待采集" : d.svcActive === "active" ? (d.udpListening ? "中继在线" : "端口未监听") : "已停止";

  return (
    <div>
      {dialog}

      <header className="page-heading">
        <div className="heading-identity">
          <Tag tone={relayTone}>{relayLabel}</Tag>
          <h1>云端中继</h1>
          <span className="host-ip">{host ? `${host}:${relayPort}` : "未配置"}</span>
        </div>
        <Button size="sm" variant="subtle" icon={<IconRefresh size={14} />} loading={busy} onClick={() => void refresh()}>刷新采集</Button>
      </header>
      <section className="hero-shell" aria-label="云端中继控制">
        <div className="summary-row">
          <div className="summary-info">
            {d?.ok && <Tag tone={d.tuningApplied ? "info" : "muted"}>{d.tuningApplied ? "UDP 缓冲 7.5 MB" : "UDP 缓冲未调优"}</Tag>}
            <span title="该探测跳过证书校验，只说明地址可达并返回了健康内容，不证明对端身份或证书有效">{d ? `https://${d.host}/healthz · ${d.health.status != null ? `HTTP ${d.health.status}` : "等待探测"}${d.health.error ? ` · ${d.health.error}` : ""}${d.health.ms > 0 ? ` · ${d.health.ms} ms` : ""} · 跳过证书校验，仅作可达性参考` : "正在采集中继状态与 /healthz 探测…"}</span>
          </div>
          <ToggleSwitch checked={auto} onChange={setAuto} label="10 秒自动刷新" />
        </div>
        <div className="hero-dock" role="group" aria-label="中继快捷操作">
          <DockButton icon={<IconPlay size={13} />} disabled={!!opBusy} loading={opBusy === "StartRelay"} onClick={() => void runOp("StartRelay")}>启动中继</DockButton>
          <DockButton icon={<IconRefresh size={14} />} disabled={!!opBusy} loading={opBusy === "RestartRelay"} onClick={() => void runOp("RestartRelay")}>重启中继</DockButton>
          <DockButton className="danger" icon={<IconStop size={13} />} disabled={!!opBusy} loading={opBusy === "StopRelay"} onClick={() => void runOp("StopRelay")}>停止中继</DockButton>
          <DockButton icon={<IconSliders size={14} />} disabled={!!opBusy} loading={opBusy === "ApplyUdpTuning"} onClick={() => void runOp("ApplyUdpTuning")}>{d?.tuningApplied ? "重新应用 7.5 MB" : "应用 7.5 MB 缓冲"}</DockButton>
          <DockButton disabled={!!opBusy} loading={opBusy === "RevertUdpTuning"} onClick={() => void runOp("RevertUdpTuning")}>按基线恢复缓冲</DockButton>
        </div>
      </section>

      {error && (
        <InfoBar tone="bad" title="采集失败" className="mt-3">
          {error}
        </InfoBar>
      )}
      {!info?.sshKeyPresent && info && (
        <InfoBar tone="warn" title="未找到本地 SSH 密钥" className="mt-3">
          请在 config.json 中填写 sshKeyPath，指向本机有效的私钥文件（只传路径，程序不会读取私钥内容）。
        </InfoBar>
      )}

      {lastOp && (
        <InfoBar tone={lastOp.ok ? "good" : "bad"} title={`最近操作：${lastOp.label}`} className="mt-3">
          {lastOp.message}（耗时 {(lastOp.elapsedMs / 1000).toFixed(1)} 秒）
        </InfoBar>
      )}

      <SectionTitle extra={d && <span className="section-sub">采集于 {relativeTime(d.checkedAtMs, now)} · SSH {(d.sshMs / 1000).toFixed(1)} 秒</span>}>资源负载与 UDP 健壮性</SectionTitle>
      {!d ? (
        <div className="win-card">
          <EmptyHint>{busy ? "正在经 SSH 采集中继主机实时遥测（含 2 秒网卡采样）…" : "暂无采集数据，点击右上角「刷新」采集"}</EmptyHint>
        </div>
      ) : (
        <>
          <div className="bento-2 relay-grid">
            <section className="card metric-card">
              <h3 className="card-title">服务器负载</h3>
              <div className="kpi-row">
                <Kpi label="tailscaled CPU" value={d.tsCpuPct?.toFixed(1) ?? "—"} unit="%" />
                <Kpi label="内存占用" value={d.tsRssMb?.toFixed(1) ?? "—"} unit="MB" />
                <Kpi label="可用物理内存" value={formatInt(d.memAvailMib)} unit="MiB" />
              </div>
            </section>
            <section className="card metric-card">
              <h3 className="card-title">UDP 缓冲区与错误</h3>
              <div className="kpi-row">
                <Kpi label="rmem_max" value={<span className="text-[13px]">{formatBufferSize(d.rmemMax)}</span>} />
                <Kpi label="RcvbufErrors" value={<span style={{ color: d.udp.rcvbufErrors === 0 ? "var(--good)" : (d.udp.rcvbufErrors ?? 0) > 0 ? "var(--bad)" : undefined }}>{formatInt(d.udp.rcvbufErrors)}</span>} />
                <Kpi label="/healthz 状态" value={<span style={{ color: d.health.ok ? "var(--good)" : undefined }}>{d.health.status ?? "—"}</span>} />
              </div>
            </section>
          </div>
          <SectionTitle>实时遥测与主机属性</SectionTitle>
          <section className="card metric-card">
            <div><h3 className="card-title">网卡吞吐与 UDP 丢包监测</h3><p className="card-sub">{d.netIf || "eth0"} · 内核 UDP 错误计数</p></div>
            <div className="kpi-row kpi-row-wide">
              <Kpi label={`${d.netIf || "eth0"} 入站`} value={formatMbps(d.rxMbps)} unit="Mbps" />
              <Kpi label={`${d.netIf || "eth0"} 出站`} value={formatMbps(d.txMbps)} unit="Mbps" />
              <Kpi label="InErrors" value={<span style={{ color: (d.udp.inErrors ?? 0) > 0 ? "var(--bad)" : undefined }}>{formatInt(d.udp.inErrors)}</span>} />
              <Kpi label="SndbufErrors" value={<span style={{ color: (d.udp.sndbufErrors ?? 0) > 0 ? "var(--bad)" : undefined }}>{formatInt(d.udp.sndbufErrors)}</span>} />
            </div>
            <div className="detail-rows">
              <SubRow label="Peer Relay 监听" description={`静态端点 ${d.relayEndpoints || "-"}`} indent={false}>
                tailscaled {d.svcActive || "-"} · UDP {d.relayPort} {d.udpListening ? `监听中 (${d.udpListenProc || "tailscaled"})` : "未监听"}
              </SubRow>
              <SubRow label="UDP 持久化配置" indent={false}>{d.tuningFile ? "已写入" : "未写入"}</SubRow>
              <SubRow label="最大收发缓冲 (rmem_max / wmem_max)" indent={false}>
                <span className="font-mono text-[12.5px] text-[var(--text-primary)]">
                  {formatInt(d.rmemMax)} / {formatInt(d.wmemMax)}
                </span>
                <span className="text-[12px] text-[var(--text-tertiary)]">({formatBufferSize(d.rmemMax)})</span>
              </SubRow>
              <SubRow label="默认收发缓冲 (rmem_default / wmem_default)" indent={false}>
                <span className="font-mono text-[12.5px] text-[var(--text-primary)]">
                  {formatInt(d.rmemDefault)} / {formatInt(d.wmemDefault)}
                </span>
                <span className="text-[12px] text-[var(--text-tertiary)]">({formatBufferSize(d.rmemDefault)})</span>
              </SubRow>
              {d.udp.inDatagrams != null && (
                <SubRow label="累计 UDP 收发包" indent={false}>
                  <span className="font-mono text-[12.5px]">
                    收 {formatInt(d.udp.inDatagrams)} / 发 {formatInt(d.udp.outDatagrams)}
                  </span>
                </SubRow>
              )}
            </div>
          </section>

          <section className="card metric-card mt-3">
            <div><h3 className="card-title">主机资源与实例信息</h3><p className="card-sub">数据来自中继主机上的只读采集脚本</p></div>
            <div className="detail-rows">
              <SubRow label={`系统平均负载（${d.ncpu ?? 2} 核）`} indent={false}>
                <span className="font-mono text-[var(--text-primary)]">{d.loadavg || "-"}</span>
              </SubRow>
              <SubRow label="物理内存余量" description="余量过低时中继转发会开始丢包" indent={false}>
                <div className="flex w-[220px] flex-col items-end gap-1.5">
                  <span className="font-mono text-[12.5px] text-[var(--text-primary)]">
                    {d.memAvailMib != null && d.memTotalMib
                      ? `可用 ${formatInt(d.memAvailMib)} / ${formatInt(d.memTotalMib)} MiB（已用 ${Math.round((1 - d.memAvailMib / d.memTotalMib) * 100)}%）`
                      : "-"}
                  </span>
                  {d.memAvailMib != null && d.memTotalMib ? (
                    <ProgressBar ratio={1 - d.memAvailMib / d.memTotalMib} tone={d.memAvailMib < 200 ? "bad" : d.memAvailMib < 400 ? "warn" : "info"} />
                  ) : null}
                </div>
              </SubRow>
              <SubRow label="本机到中继路径" indent={false}>
                <span>{d.tailnetPath || "-"}</span>
              </SubRow>
              <SubRow label="Tailscale 版本与运行状态" indent={false}>
                <span className="font-mono text-[12.5px]">
                  v{d.tsVersion || "-"} · 已运行 {formatUptime(d.uptimeS)} · 开机自启：{d.svcEnabled === "enabled" ? "已启用" : d.svcEnabled || "-"}
                </span>
              </SubRow>
            </div>
          </section>
        </>
      )}
    </div>
  );
}
