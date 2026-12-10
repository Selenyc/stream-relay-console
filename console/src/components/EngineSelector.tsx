import type { ActiveEngine } from "../api/tauri";

export function EngineSelector({ value, onChange, logs = false, disabled = false }: {
  value: ActiveEngine;
  onChange: (engine: ActiveEngine) => void;
  logs?: boolean;
  disabled?: boolean;
}) {
  return (
    <div className="engine-switch" role="group" aria-label={logs ? "日志引擎" : "串流引擎"}>
      {(["osmium", "apollo"] as const).map((engine) => (
        <button
          key={engine}
          type="button"
          className={engine === value ? "engine-btn active" : "engine-btn"}
          aria-pressed={engine === value}
          disabled={disabled}
          onClick={() => onChange(engine)}
        >
          {engine === "osmium" ? "Osmium" : "Apollo"}
          {logs && " 日志"}
        </button>
      ))}
    </div>
  );
}
