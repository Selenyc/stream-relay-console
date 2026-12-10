// 实时吞吐与延迟折线图
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { formatClock } from "../lib/format";

export interface ChartSample {
  t: number;
  tx: number | null;
  rx: number | null;
  lat: number | null;
}

const SERIES = {
  tx: { name: "发送", color: "var(--chart-s1)" },
  rx: { name: "接收", color: "var(--chart-s2)" },
  lat: { name: "延迟", color: "var(--chart-s3)" },
} as const;

const GAP_MS = 5000;
const M = { l: 42, r: 50, t: 10, b: 22 };
const H_RATE = 124;
const H_LAT = 74;
const PANEL_GAP = 24;

function niceMax(v: number, floor: number): number {
  const target = Math.max(v * 1.18, floor);
  const exp = Math.pow(10, Math.floor(Math.log10(target)));
  for (const m of [1, 2, 2.5, 5, 10]) {
    if (m * exp >= target) return m * exp;
  }
  return 10 * exp;
}

function fmtTick(v: number): string {
  if (v === 0) return "0";
  if (v < 1) return v.toFixed(2);
  if (v < 10 && v % 1 !== 0) return v.toFixed(1);
  return String(Math.round(v));
}

function buildPath(
  samples: ChartSample[],
  key: "tx" | "rx" | "lat",
  x: (t: number) => number,
  y: (v: number) => number,
): string {
  let d = "";
  let prevT: number | null = null;
  let open = false;
  for (const s of samples) {
    const v = s[key];
    if (v == null || !Number.isFinite(v)) {
      open = false;
      prevT = null;
      continue;
    }
    const gap = prevT != null && s.t - prevT > GAP_MS;
    d += `${!open || gap ? "M" : "L"}${x(s.t).toFixed(1)},${y(v).toFixed(1)}`;
    open = true;
    prevT = s.t;
  }
  return d;
}

function buildArea(
  samples: ChartSample[],
  key: "tx" | "rx" | "lat",
  x: (t: number) => number,
  y: (v: number) => number,
  baseY: number,
): string {
  const segs: ChartSample[][] = [];
  let cur: ChartSample[] = [];
  let prevT: number | null = null;
  for (const s of samples) {
    const v = s[key];
    if (v == null || !Number.isFinite(v) || (prevT != null && s.t - prevT > GAP_MS)) {
      if (cur.length) segs.push(cur);
      cur = [];
    }
    if (v != null && Number.isFinite(v)) {
      cur.push(s);
      prevT = s.t;
    } else {
      prevT = null;
    }
  }
  if (cur.length) segs.push(cur);
  return segs
    .filter((seg) => seg.length > 1)
    .map((seg) => {
      const top = seg.map((s, i) => `${i === 0 ? "M" : "L"}${x(s.t).toFixed(1)},${y(s[key] as number).toFixed(1)}`).join("");
      return `${top}L${x(seg[seg.length - 1].t).toFixed(1)},${baseY}L${x(seg[0].t).toFixed(1)},${baseY}Z`;
    })
    .join("");
}

function lastValid(samples: ChartSample[], key: "tx" | "rx" | "lat"): ChartSample | null {
  for (let i = samples.length - 1; i >= 0; i--) {
    if (samples[i][key] != null) return samples[i];
  }
  return null;
}

function fmtVal(v: number | null, unit: string): string {
  if (v == null) return "-";
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(unit === "ms" ? 0 : 2)} ${unit}`;
}

export function RealtimeChart({
  samples,
  windowMs,
  endTime,
  latencyEnabled,
  showTable,
}: {
  samples: ChartSample[];
  windowMs: number;
  endTime: number;
  latencyEnabled: boolean;
  showTable: boolean;
}) {
  const chartId = useId();
  const wrapRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(760);
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const w = Math.floor(entries[0].contentRect.width);
      if (w > 0) setWidth(w);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const visible = useMemo(() => samples.filter((s) => s.t >= endTime - windowMs - 2000), [samples, endTime, windowMs]);

  const totalH = M.t + H_RATE + PANEL_GAP + H_LAT + M.b;
  const x0 = M.l;
  const x1 = Math.max(M.l + 60, width - M.r);
  const x = (t: number) => x0 + ((t - (endTime - windowMs)) / windowMs) * (x1 - x0);

  const rateMax = niceMax(Math.max(0, ...visible.map((s) => Math.max(s.tx ?? 0, s.rx ?? 0))), 1);
  const latMax = niceMax(Math.max(0, ...visible.map((s) => s.lat ?? 0)), 20);

  const rateTop = M.t;
  const rateBase = M.t + H_RATE;
  const latTop = rateBase + PANEL_GAP;
  const latBase = latTop + H_LAT;
  const yRate = (v: number) => rateBase - (Math.min(v, rateMax) / rateMax) * H_RATE;
  const yLat = (v: number) => latBase - (Math.min(v, latMax) / latMax) * H_LAT;

  const rateTicks = [0, rateMax / 2, rateMax];
  const latTicks = [0, latMax / 2, latMax];
  const timeTicks = [120, 90, 60, 30, 0].filter((s) => s * 1000 <= windowMs);

  const lastTx = lastValid(visible, "tx");
  const lastRx = lastValid(visible, "rx");
  const lastLat = lastValid(visible, "lat");

  let txLabelY = lastTx ? yRate(lastTx.tx as number) : 0;
  let rxLabelY = lastRx ? yRate(lastRx.rx as number) : 0;
  if (lastTx && lastRx && Math.abs(txLabelY - rxLabelY) < 14) {
    const mid = (txLabelY + rxLabelY) / 2;
    if (txLabelY <= rxLabelY) {
      txLabelY = mid - 7;
      rxLabelY = mid + 7;
    } else {
      txLabelY = mid + 7;
      rxLabelY = mid - 7;
    }
  }

  const onMove = (e: PointerEvent<SVGRectElement>) => {
    if (!visible.length) return;
    const rect = (e.currentTarget.ownerSVGElement as SVGSVGElement).getBoundingClientRect();
    const px = e.clientX - rect.left;
    let best = 0;
    let bestD = Infinity;
    visible.forEach((s, i) => {
      const d = Math.abs(x(s.t) - px);
      if (d < bestD) {
        bestD = d;
        best = i;
      }
    });
    setHoverIdx(best);
  };

  const onKey = (e: KeyboardEvent<SVGSVGElement>) => {
    if (!visible.length) return;
    if (e.key === "ArrowLeft") setHoverIdx((i) => Math.max(0, (i ?? visible.length) - 1));
    else if (e.key === "ArrowRight") setHoverIdx((i) => Math.min(visible.length - 1, (i ?? -1) + 1));
    else if (e.key === "Escape") setHoverIdx(null);
  };

  const hover = hoverIdx != null ? visible[hoverIdx] : null;
  const hoverX = hover ? x(hover.t) : 0;
  const tipLeft = hover ? (hoverX > width - 196 ? hoverX - 172 : hoverX + 12) : 0;

  return (
    <div>
      <div ref={wrapRef} className="relative w-full select-none">
        <svg
          width={width}
          height={totalH}
          role="img"
          aria-label="近 2 分钟实时码率与延迟"
          tabIndex={0}
          onKeyDown={onKey}
          onBlur={() => setHoverIdx(null)}
          className="block outline-none focus-visible:ring-1 focus-visible:ring-[var(--accent)]"
        >
          <defs>
            {(["tx", "rx", "lat"] as const).map((key) => (
              <linearGradient key={key} id={`${chartId}-${key}`} x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stopColor={SERIES[key].color} stopOpacity={key === "tx" ? 0.32 : 0.18} />
                <stop offset="100%" stopColor={SERIES[key].color} stopOpacity={0} />
              </linearGradient>
            ))}
            <clipPath id={`${chartId}-rate`}><rect x={x0} y={rateTop} width={x1 - x0} height={H_RATE} rx={8} /></clipPath>
            <clipPath id={`${chartId}-latency`}><rect x={x0} y={latTop} width={x1 - x0} height={H_LAT} rx={8} /></clipPath>
          </defs>
          {/* 码率面板 */}
          <rect
            x={x0}
            y={rateTop}
            width={Math.max(0, x1 - x0)}
            height={H_RATE}
            rx={8}
            fill="var(--chart-surface)"
            stroke="var(--chart-axis)"
            strokeWidth={1}
          />
          {rateTicks.map((v, idx) => (
            <g key={`rt${v}`}>
              {idx > 0 && idx < rateTicks.length - 1 && (
                <line x1={x0} x2={x1} y1={yRate(v)} y2={yRate(v)} stroke="var(--chart-grid)" strokeWidth={1} strokeDasharray="4 4" />
              )}
              <text x={x0 - 8} y={yRate(v)} textAnchor="end" dominantBaseline="middle" fill="var(--text-tertiary)" fontSize="11.5" className="tabular-nums">
                {fmtTick(v)}
              </text>
            </g>
          ))}
          {timeTicks.slice(1, -1).map((s) => (
            <line key={`vg1-${s}`} x1={x(endTime - s * 1000)} x2={x(endTime - s * 1000)} y1={rateTop} y2={rateBase} stroke="var(--chart-grid)" strokeWidth={1} strokeDasharray="4 4" />
          ))}
          <text x={x0 + 6} y={rateTop + 5} textAnchor="start" dominantBaseline="hanging" fill="var(--text-tertiary)" fontSize="11">
            Mbps
          </text>

          <g clipPath={`url(#${chartId}-rate)`}>
            <path d={buildArea(visible, "tx", x, yRate, rateBase)} fill={`url(#${chartId}-tx)`} />
            <path d={buildArea(visible, "rx", x, yRate, rateBase)} fill={`url(#${chartId}-rx)`} />
            <path d={buildPath(visible, "rx", x, yRate)} fill="none" stroke={SERIES.rx.color} strokeWidth={1.8} strokeLinejoin="round" />
            <path d={buildPath(visible, "tx", x, yRate)} fill="none" stroke={SERIES.tx.color} strokeWidth={2.2} strokeLinejoin="round" />
          </g>

          {lastRx && (
            <>
              <circle cx={x(lastRx.t)} cy={yRate(lastRx.rx as number)} r={3} fill={SERIES.rx.color} />
              <text x={x1 + 6} y={rxLabelY} dominantBaseline="middle" fill="var(--text-secondary)" fontSize="12" className="tabular-nums">
                {(lastRx.rx as number).toFixed(2)}
              </text>
            </>
          )}
          {lastTx && (
            <>
              <circle cx={x(lastTx.t)} cy={yRate(lastTx.tx as number)} r={3} fill={SERIES.tx.color} />
              <text x={x1 + 6} y={txLabelY} dominantBaseline="middle" fill="var(--text-primary)" fontSize="12" fontWeight={600} className="tabular-nums">
                {(lastTx.tx as number).toFixed(2)}
              </text>
            </>
          )}

          {/* ---- 延迟面板 ---- */}
          <rect
            x={x0}
            y={latTop}
            width={Math.max(0, x1 - x0)}
            height={H_LAT}
            rx={8}
            fill="var(--chart-surface)"
            stroke="var(--chart-axis)"
            strokeWidth={1}
          />
          {(latencyEnabled ? latTicks : [0]).map((v, idx) => (
            <g key={`lt${v}`}>
              {idx > 0 && idx < latTicks.length - 1 && (
                <line x1={x0} x2={x1} y1={yLat(v)} y2={yLat(v)} stroke="var(--chart-grid)" strokeWidth={1} strokeDasharray="4 4" />
              )}
              <text x={x0 - 8} y={yLat(v)} textAnchor="end" dominantBaseline="middle" fill="var(--text-tertiary)" fontSize="11.5" className="tabular-nums">
                {fmtTick(v)}
              </text>
            </g>
          ))}
          {timeTicks.slice(1, -1).map((s) => (
            <line key={`vg2-${s}`} x1={x(endTime - s * 1000)} x2={x(endTime - s * 1000)} y1={latTop} y2={latBase} stroke="var(--chart-grid)" strokeWidth={1} strokeDasharray="4 4" />
          ))}
          <text x={x0 + 6} y={latTop + 5} textAnchor="start" dominantBaseline="hanging" fill="var(--text-tertiary)" fontSize="11">
            ms
          </text>

          {latencyEnabled ? (
            <>
              <g clipPath={`url(#${chartId}-latency)`}>
                <path d={buildArea(visible, "lat", x, yLat, latBase)} fill={`url(#${chartId}-lat)`} />
                <path d={buildPath(visible, "lat", x, yLat)} fill="none" stroke={SERIES.lat.color} strokeWidth={1.6} strokeDasharray="5 4" strokeLinejoin="round" />
              </g>
              {lastLat && (
                <>
                  <circle cx={x(lastLat.t)} cy={yLat(lastLat.lat as number)} r={3} fill={SERIES.lat.color} />
                  <text x={x1 + 6} y={yLat(lastLat.lat as number)} dominantBaseline="middle" fill="var(--text-primary)" fontSize="12" fontWeight={600} className="tabular-nums">
                    {Math.round(lastLat.lat as number)}
                  </text>
                </>
              )}
            </>
          ) : (
            <text x={(x0 + x1) / 2} y={latTop + H_LAT / 2} textAnchor="middle" dominantBaseline="middle" fill="var(--text-tertiary)" fontSize="12.5">
              开启上方「实时延迟探测」后显示往返毫秒变化
            </text>
          )}

          {/* ---- 时间轴 ---- */}
          {timeTicks.map((s) => {
            const tx = x(endTime - s * 1000);
            return (
              <text
                key={`tt${s}`}
                x={tx}
                y={latBase + 14}
                textAnchor={s === 0 ? "end" : s * 1000 === windowMs ? "start" : "middle"}
                fill="var(--text-tertiary)"
                fontSize="11.5"
                className="tabular-nums"
              >
                {s === 0 ? "此刻" : `-${s}s`}
              </text>
            );
          })}

          {/* ---- 十字准线 ---- */}
          {hover && (
            <g pointerEvents="none">
              <line x1={hoverX} x2={hoverX} y1={rateTop} y2={latBase} stroke="var(--chart-crosshair)" strokeWidth={1} strokeDasharray="2 2" />
              {hover.tx != null && <circle cx={hoverX} cy={yRate(hover.tx)} r={3.5} fill={SERIES.tx.color} stroke="var(--chart-surface)" strokeWidth={1.5} />}
              {hover.rx != null && <circle cx={hoverX} cy={yRate(hover.rx)} r={3.5} fill={SERIES.rx.color} stroke="var(--chart-surface)" strokeWidth={1.5} />}
              {latencyEnabled && hover.lat != null && <circle cx={hoverX} cy={yLat(hover.lat)} r={3.5} fill={SERIES.lat.color} stroke="var(--chart-surface)" strokeWidth={1.5} />}
            </g>
          )}
          <rect
            x={x0}
            y={rateTop}
            width={Math.max(0, x1 - x0)}
            height={latBase - rateTop}
            fill="transparent"
            onPointerMove={onMove}
            onPointerLeave={() => setHoverIdx(null)}
          />
        </svg>

        {hover && (
          <div
            className="pointer-events-none absolute z-10 w-[160px] rounded-[6px] border border-[var(--border-flyout)] bg-[var(--bg-flyout)] px-3 py-2 text-[12px]"
            style={{ left: tipLeft, top: 8, boxShadow: "var(--shadow-flyout)" }}
          >
            <div className="mb-1 font-mono text-[11.5px] text-[var(--text-tertiary)] tabular-nums">{formatClock(hover.t)}</div>
            {(["tx", "rx"] as const).map((k) => (
              <div key={k} className="flex items-center justify-between gap-2 py-0.5">
                <span className="flex items-center gap-1.5 text-[var(--text-secondary)]">
                  <span className="inline-block h-2 w-2 rounded-[2px]" style={{ backgroundColor: SERIES[k].color }} />
                  {SERIES[k].name}
                </span>
                <span className="font-medium text-[var(--text-primary)] tabular-nums">{fmtVal(hover[k], "Mbps")}</span>
              </div>
            ))}
            {latencyEnabled && (
              <div className="flex items-center justify-between gap-2 py-0.5">
                <span className="flex items-center gap-1.5 text-[var(--text-secondary)]">
                  <span className="inline-block h-2 w-2 rounded-[2px]" style={{ backgroundColor: SERIES.lat.color }} />
                  延迟
                </span>
                <span className="font-medium text-[var(--text-primary)] tabular-nums">{hover.lat == null ? "超时" : fmtVal(hover.lat, "ms")}</span>
              </div>
            )}
          </div>
        )}
      </div>

      {showTable && (
        <div className="mt-3 max-h-44 overflow-auto rounded-[4px] border border-[var(--border-divider)] bg-[var(--chart-surface)]">
          <table className="w-full text-[12px] tabular-nums">
            <thead className="sticky top-0 border-b border-[var(--border-divider)] bg-[var(--bg-card)] text-[var(--text-secondary)]">
              <tr>
                <th className="px-3 py-1.5 text-left font-medium">时间</th>
                <th className="px-3 py-1.5 text-right font-medium">发送 Mbps</th>
                <th className="px-3 py-1.5 text-right font-medium">接收 Mbps</th>
                <th className="px-3 py-1.5 text-right font-medium">延迟 ms</th>
              </tr>
            </thead>
            <tbody>
              {[...visible]
                .reverse()
                .slice(0, 30)
                .map((s) => (
                  <tr key={s.t} className="border-t border-[var(--border-divider)] text-[var(--text-secondary)]">
                    <td className="px-3 py-1 font-mono text-[12px]">{formatClock(s.t)}</td>
                    <td className="px-3 py-1 text-right text-[var(--text-primary)]">{s.tx == null ? "-" : s.tx.toFixed(2)}</td>
                    <td className="px-3 py-1 text-right">{s.rx == null ? "-" : s.rx.toFixed(2)}</td>
                    <td className="px-3 py-1 text-right">{s.lat == null ? "-" : Math.round(s.lat)}</td>
                  </tr>
                ))}
              {!visible.length && (
                <tr>
                  <td colSpan={4} className="px-3 py-4 text-center text-[var(--text-tertiary)]">
                    暂无采样数据
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/** 简洁图例条 */
export function ChartLegend({ items }: { items: Array<{ key: keyof typeof SERIES; value: string }> }) {
  return (
    <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-[12px]">
      {items.map((it) => (
        <span key={it.key} className="inline-flex items-center gap-2 text-[var(--text-secondary)]">
          <span className="inline-block h-2.5 w-2.5 rounded-[2px]" style={{ backgroundColor: SERIES[it.key].color }} aria-hidden="true" />
          <span>{SERIES[it.key].name}</span>
          <span className="font-mono font-semibold text-[var(--text-primary)] tabular-nums">{it.value}</span>
        </span>
      ))}
    </div>
  );
}
