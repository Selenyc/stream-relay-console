// Windows 11 原生风格 Toast 提示与 WinUI 3 ContentDialog 二次确认框
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { IconAlert, IconCheck, IconInfo, IconX } from "./Icons";
import { Button } from "./ui";

type ToastKind = "success" | "error" | "info" | "warn";
interface ToastItem {
  id: number;
  kind: ToastKind;
  title: string;
  detail?: string;
}

interface ToastApi {
  push: (kind: ToastKind, title: string, detail?: string) => void;
}

const ToastCtx = createContext<ToastApi>({ push: () => {} });

export function useToast(): ToastApi {
  return useContext(ToastCtx);
}

const toastMeta: Record<ToastKind, { color: string; bg: string; icon: ReactNode }> = {
  success: { color: "var(--status-good)", bg: "var(--status-good-bg)", icon: <IconCheck size={14} /> },
  error: { color: "var(--status-bad)", bg: "var(--status-bad-bg)", icon: <IconX size={14} /> },
  warn: { color: "var(--status-warn)", bg: "var(--status-warn-bg)", icon: <IconAlert size={14} /> },
  info: { color: "var(--status-info)", bg: "var(--status-info-bg)", icon: <IconInfo size={14} /> },
};

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);
  const seq = useRef(1);

  const dismiss = useCallback((id: number) => setItems((xs) => xs.filter((x) => x.id !== id)), []);

  const push = useCallback(
    (kind: ToastKind, title: string, detail?: string) => {
      const id = seq.current++;
      setItems((xs) => [...xs.slice(-3), { id, kind, title, detail }]);
      const ttl = kind === "error" ? 9000 : kind === "warn" ? 7000 : 4500;
      window.setTimeout(() => dismiss(id), ttl);
    },
    [dismiss],
  );

  const api = useMemo(() => ({ push }), [push]);

  return (
    <ToastCtx.Provider value={api}>
      {children}
      <div className="pointer-events-none fixed bottom-5 right-5 z-50 flex w-[360px] flex-col gap-2" aria-live="polite">
        {items.map((t) => {
          const m = toastMeta[t.kind];
          return (
            <div
              key={t.id}
              className="win-enter pointer-events-auto flex items-start gap-3 rounded-[8px] border border-[var(--border-flyout)] bg-[var(--bg-flyout)] px-4 py-3"
              style={{ boxShadow: "var(--shadow-flyout)" }}
            >
              <span
                className="mt-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full"
                style={{ color: m.color, backgroundColor: m.bg }}
              >
                {m.icon}
              </span>
              <div className="min-w-0 flex-1">
                <div className="text-[13px] font-semibold text-[var(--text-primary)]">{t.title}</div>
                {t.detail && (
                  <div className="mt-0.5 max-h-24 overflow-auto whitespace-pre-wrap break-words text-[12px] leading-relaxed text-[var(--text-secondary)]">
                    {t.detail}
                  </div>
                )}
              </div>
              <button
                type="button"
                onClick={() => dismiss(t.id)}
                className="shrink-0 rounded-[4px] p-1 text-[var(--text-tertiary)] hover:bg-[var(--bg-subtle-hover)] hover:text-[var(--text-primary)]"
                aria-label="关闭"
              >
                <IconX size={13} />
              </button>
            </div>
          );
        })}
      </div>
    </ToastCtx.Provider>
  );
}

export interface ConfirmOptions {
  title: string;
  body: ReactNode;
  confirmText: string;
  danger?: boolean;
}

/** WinUI 3 标准 ContentDialog（上浅/下深两段式底栏，Esc 取消，Enter 不默认确认） */
export function ConfirmDialog({
  open,
  options,
  onCancel,
  onConfirm,
}: {
  open: boolean;
  options: ConfirmOptions | null;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    cancelRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onCancel]);

  if (!open || !options) return null;
  return (
    <div
      className="fixed inset-0 z-40 flex items-center justify-center p-6"
      style={{ backgroundColor: "var(--bg-backdrop)" }}
      onMouseDown={onCancel}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        className="dialog-enter w-full max-w-[440px] overflow-hidden rounded-[8px] border border-[var(--border-flyout)] bg-[var(--bg-dialog)]"
        style={{ boxShadow: "var(--shadow-dialog)" }}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="p-6">
          <h2 id="confirm-title" className="font-[family-name:var(--font-display)] text-[18px] font-semibold text-[var(--text-primary)]">
            {options.title}
          </h2>
          <div className="mt-2.5 text-[13px] leading-relaxed text-[var(--text-secondary)]">{options.body}</div>
        </div>
        <div className="flex justify-end gap-2 border-t border-[var(--border-divider)] bg-[var(--bg-dialog-footer)] px-6 py-4">
          <Button variant={options.danger ? "danger" : "accent"} onClick={onConfirm}>
            {options.confirmText}
          </Button>
          <Button ref={cancelRef} variant="standard" onClick={onCancel}>
            取消
          </Button>
        </div>
      </div>
    </div>
  );
}

export function useConfirm() {
  type Pending = { options: ConfirmOptions; resolve: (v: boolean) => void };
  const [state, setState] = useState<Pending | null>(null);
  const pendingRef = useRef<Pending | null>(null);
  useEffect(() => () => {
    pendingRef.current?.resolve(false);
    pendingRef.current = null;
  }, []);
  const confirm = useCallback(
    (options: ConfirmOptions) =>
      new Promise<boolean>((resolve) => {
        pendingRef.current?.resolve(false);
        const next = { options, resolve };
        pendingRef.current = next;
        setState(next);
      }),
    [],
  );
  const close = useCallback((v: boolean) => {
    const pending = pendingRef.current;
    pendingRef.current = null;
    setState(null);
    pending?.resolve(v);
  }, []);
  const dialog = (
    <ConfirmDialog open={!!state} options={state?.options ?? null} onCancel={() => close(false)} onConfirm={() => close(true)} />
  );
  return { confirm, dialog };
}
