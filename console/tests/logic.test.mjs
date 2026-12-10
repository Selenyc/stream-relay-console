import test from "node:test";
import assert from "node:assert/strict";
import { formatBytes, formatKbpsAsMbps, formatBufferSize, formatClock,
  formatDateTime, formatIso, formatMs, relativeTime } from "../src/lib/format.ts";
import { initTheme } from "../src/lib/theme.ts";
import { computeGlobal } from "../src/lib/apolloState.ts";

test("容量使用二进制单位，流量使用十进制单位", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1024), "1.0 KB");
  assert.equal(formatKbpsAsMbps(73450), "73.5 Mbps");
  assert.equal(formatBufferSize(1_000_000), "1.0 MB");
});

test("缺失与非有限采样显示占位", () => {
  for (const value of [null, undefined, NaN, Infinity, -Infinity]) {
    for (const format of [formatBytes, formatKbpsAsMbps, formatBufferSize, formatMs, formatDateTime, formatClock]) {
      assert.equal(format(value), "-");
    }
  }
});

test("时间边界和无法解析的原始时间", () => {
  assert.equal(formatMs(0.5), "<1 ms");
  assert.equal(relativeTime(1000, 61000), "1 分钟前");
  assert.equal(formatClock(1e20), "-");
  assert.equal(formatIso("unknown"), "unknown");
});

test("主题读取本地偏好，禁用存储或值非法时采用浅色", (t) => {
  const root = { dataset: {}, style: {} };
  const original = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", { configurable: true, get: () => storage });
  t.after(() => {
    if (original) Object.defineProperty(globalThis, "localStorage", original);
    else delete globalThis.localStorage;
  });
  Object.defineProperty(globalThis, "document", { configurable: true, value: { documentElement: root } });
  t.after(() => { delete globalThis.document; });
  let storage;
  for (const [saved, expected] of [["dark", "dark"], ["light", "light"], ["legacy", "light"], [null, "light"], [undefined, "light"]]) {
    storage = { getItem: () => {
      if (saved === undefined) throw Error("storage unavailable");
      return saved;
    } };
    assert.equal(initTheme(), expected);
    assert.equal(root.dataset.theme, expected);
    assert.equal(root.style.colorScheme, expected);
  }
});

const running = { state: "running" };
const network = { available: true, backendState: "Running", peers: [] };
const ports = [47984, 47989, 47990, 48010].map((port) => ({ port, listening: true }));
test("Apollo 缺少端口证据或仅部分监听时不能显示就绪", () => {
  for (const sample of [null, [], [ports[0], { ...ports[1], listening: false }]]) {
    assert.equal(computeGlobal(running, running, null, network, sample).tone, "warn");
  }
  assert.equal(computeGlobal(running, running, null, network, ports).tone, "good");
});

test("Tailscale 状态缺失与待登录不显示就绪", () => {
  for (const backendState of ["", "NeedsLogin"]) {
    assert.equal(computeGlobal(running, running, null, { ...network, backendState }, ports).tone, "warn");
  }
});
