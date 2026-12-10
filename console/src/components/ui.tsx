// Windows 11 Settings / WinUI 3 原生规范组件库
import { useState, type ComponentProps, type ReactNode } from "react";
import { cx } from "../lib/format";
import { IconAlert, IconCheck, IconChevronDown, IconInfo, IconX } from "./Icons";

export type Tone = "good" | "warn" | "bad" | "info" | "muted";

const toneColorVar: Record<Tone, string> = {
  good: "var(--status-good)",
  warn: "var(--status-warn)",
  bad: "var(--status-bad)",
  info: "var(--status-info)",
  muted: "var(--status-muted)",
};

const toneBgVar: Record<Tone, string> = {
  good: "var(--status-good-bg)",
  warn: "var(--status-warn-bg)",
  bad: "var(--status-bad-bg)",
  info: "var(--status-info-bg)",
  muted: "var(--status-muted-bg)",
};

const toneBorderVar: Record<Tone, string> = {
  good: "var(--status-good-border)",
  warn: "var(--status-warn-border)",
  bad: "var(--status-bad-border)",
  info: "var(--status-info-border)",
  muted: "var(--status-muted-border)",
};

/** 页面主标题（对齐 Windows 11 设置 28px Semibold） */
export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: ReactNode;
  subtitle?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <header className="mb-5 flex flex-wrap items-end justify-between gap-4">
      <div className="min-w-0">
        <h1 className="font-[family-name:var(--font-display)] text-[26px] font-semibold leading-tight tracking-[-0.01em] text-[var(--text-primary)]">
          {title}
        </h1>
        {subtitle && <p className="mt-1 text-[13px] text-[var(--text-secondary)]">{subtitle}</p>}
      </div>
      {actions && <div className="flex shrink-0 flex-wrap items-center gap-2.5">{actions}</div>}
    </header>
  );
}

/** 分组小标题（Windows 11 设置 14px Semibold） */
export function SectionTitle({
  children,
  extra,
  className,
}: {
  children: ReactNode;
  extra?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cx("section-head gap-3", className)}>
      <h2 className="section-title">{children}</h2>
      {extra && <div className="flex shrink-0 items-center gap-2">{extra}</div>}
    </div>
  );
}

/** 扁平状态圆点（克制无发光、无呼吸扩散动画） */
export function StatusDot({ tone, className }: { tone: Tone; className?: string }) {
  return (
    <span
      className={cx("inline-block h-2 w-2 shrink-0 rounded-full", className)}
      style={{ backgroundColor: toneColorVar[tone] }}
      aria-hidden="true"
    />
  );
}

/** 克制状态文字（dot + 文字，Win11 设置默认状态表达） */
export function StatusText({ tone, children, className }: { tone: Tone; children: ReactNode; className?: string }) {
  return (
    <span className={cx("inline-flex items-center gap-1.5 whitespace-nowrap text-[13px]", className)}>
      <StatusDot tone={tone} />
      <span className="text-[var(--text-secondary)]">{children}</span>
    </span>
  );
}

/** 路径与状态胶囊 */
export function Tag({ tone, children, className, title }: { tone: Tone; children: ReactNode; className?: string; title?: string }) {
  return (
    <span
      className={cx("pill", className)}
      title={title}
      style={{
        color: toneColorVar[tone],
        backgroundColor: toneBgVar[tone],
        borderColor: toneBorderVar[tone],
      }}
    >
      {children}
    </span>
  );
}

/** Win11 Settings 单行 SettingCard（单层扁平，绝不套娃） */
export function SettingCard({
  icon,
  title,
  description,
  extra,
  children,
  className,
  onClick,
}: {
  icon?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  extra?: ReactNode;
  /** 可选附加底部展开区（无缝贴合在同一张卡底部，不嵌套第二层圆角卡片） */
  children?: ReactNode;
  className?: string;
  onClick?: () => void;
}) {
  const rowContent = (
    <>
      <div className="flex min-w-0 flex-1 items-center gap-4">
        {icon && <span className="flex h-5 w-5 shrink-0 items-center justify-center text-[var(--text-secondary)]">{icon}</span>}
        <div className="min-w-0 flex-1">
          <div className="text-[14px] font-normal leading-snug text-[var(--text-primary)]">{title}</div>
          {description && <div className="mt-0.5 text-[12.5px] leading-snug text-[var(--text-secondary)]">{description}</div>}
        </div>
      </div>
      {extra && <div className="flex shrink-0 flex-wrap items-center gap-2">{extra}</div>}
    </>
  );

  return (
    <section className={cx("win-card overflow-hidden", className)}>
      {onClick ? (
        <button
          type="button"
          onClick={onClick}
          className="flex min-h-[64px] w-full cursor-pointer items-center justify-between gap-4 px-4 py-3 text-left transition-colors hover:bg-[var(--bg-card-hover)]"
        >
          {rowContent}
        </button>
      ) : (
        <div className="flex min-h-[64px] flex-wrap items-center justify-between gap-4 px-4 py-3">{rowContent}</div>
      )}
      {children && <div className="border-t border-[var(--border-divider)] bg-[var(--bg-card-secondary)]">{children}</div>}
    </section>
  );
}

/** Win11 Settings 可折叠 SettingExpander（点击整行平滑展开下方二级行） */
export function SettingExpander({
  icon,
  title,
  description,
  extra,
  defaultOpen = false,
  open: controlledOpen,
  onOpenChange,
  children,
  className,
}: {
  icon?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  extra?: ReactNode;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (v: boolean) => void;
  children: ReactNode;
  className?: string;
}) {
  const [innerOpen, setInnerOpen] = useState(defaultOpen);
  const isOpen = controlledOpen ?? innerOpen;
  const toggle = () => {
    const next = !isOpen;
    if (controlledOpen === undefined) setInnerOpen(next);
    onOpenChange?.(next);
  };

  return (
    <section className={cx("win-card overflow-hidden", className)}>
      <div
        role="button"
        tabIndex={0}
        aria-expanded={isOpen}
        onClick={toggle}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            toggle();
          }
        }}
        className="flex min-h-[64px] cursor-pointer items-center justify-between gap-4 px-4 py-3 transition-colors hover:bg-[var(--bg-card-hover)] focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-[var(--accent)]"
      >
        <div className="flex min-w-0 flex-1 items-center gap-4">
          {icon && <span className="flex h-5 w-5 shrink-0 items-center justify-center text-[var(--text-secondary)]">{icon}</span>}
          <div className="min-w-0 flex-1">
            <div className="text-[14px] font-normal leading-snug text-[var(--text-primary)]">{title}</div>
            {description && <div className="mt-0.5 text-[12.5px] leading-snug text-[var(--text-secondary)]">{description}</div>}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-3">
          {extra && (
            <div className="flex items-center gap-2" onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
              {extra}
            </div>
          )}
          <span
            className={cx(
              "flex h-7 w-7 items-center justify-center rounded-lg text-[var(--text-secondary)] transition-transform duration-150",
              isOpen && "rotate-180",
            )}
            aria-hidden="true"
          >
            <IconChevronDown size={15} />
          </span>
        </div>
      </div>

      {isOpen && <div className="border-t border-[var(--border-divider)] bg-[var(--bg-card-secondary)]">{children}</div>}
    </section>
  );
}

/** Expander 内部的扁平二级属性行（对齐 Win11 设置 52px 左缩进） */
export function SubRow({
  label,
  description,
  children,
  indent = true,
  className,
}: {
  label: ReactNode;
  description?: ReactNode;
  children: ReactNode;
  indent?: boolean;
  className?: string;
}) {
  return (
    <div
      className={cx(
        "flex min-h-[44px] flex-wrap items-center justify-between gap-3 border-t border-[var(--border-divider)] py-2.5 pr-4 first:border-t-0",
        indent ? "pl-[52px]" : "pl-4",
        className,
      )}
    >
      <div className="min-w-0">
        <div className="text-[13px] text-[var(--text-primary)]">{label}</div>
        {description && <div className="text-[12px] text-[var(--text-tertiary)]">{description}</div>}
      </div>
      <div className="flex shrink-0 items-center gap-2 text-right text-[13px] text-[var(--text-secondary)] tabular-nums">{children}</div>
    </div>
  );
}

/** WinUI 3 InfoBar（提示 / 警告 / 错误条） */
export function InfoBar({
  tone = "info",
  title,
  children,
  action,
  className,
}: {
  tone?: Exclude<Tone, "muted">;
  title?: ReactNode;
  children: ReactNode;
  action?: ReactNode;
  className?: string;
}) {
  const icon =
    tone === "good" ? (
      <IconCheck size={16} />
    ) : tone === "bad" ? (
      <IconX size={16} />
    ) : tone === "warn" ? (
      <IconAlert size={16} />
    ) : (
      <IconInfo size={16} />
    );

  return (
    <div
      className={cx("flex items-start justify-between gap-3 rounded-[8px] border px-4 py-3 text-[13px] leading-relaxed", className)}
      style={{
        backgroundColor: toneBgVar[tone],
        borderColor: toneBorderVar[tone],
      }}
    >
      <div className="flex min-w-0 items-start gap-3">
        <span className="mt-0.5 shrink-0" style={{ color: toneColorVar[tone] }}>
          {icon}
        </span>
        <div className="min-w-0 break-words text-[var(--text-primary)]">
          {title && <span className="mr-1.5 font-semibold">{title}</span>}
          <span className="text-[var(--text-secondary)]">{children}</span>
        </div>
      </div>
      {action && <div className="shrink-0">{action}</div>}
    </div>
  );
}

export function Spinner({ className }: { className?: string }) {
  return (
    <svg className={cx("h-3.5 w-3.5 animate-spin", className)} viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <circle cx="12" cy="12" r="9" stroke="currentColor" strokeOpacity="0.24" strokeWidth="2.5" />
      <path d="M21 12a9 9 0 0 0-9-9" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" />
    </svg>
  );
}

type Variant = "accent" | "standard" | "subtle" | "danger";

const variantCls: Record<Variant, string> = {
  accent: "win-btn-accent font-medium",
  standard: "win-btn-standard",
  subtle: "win-btn-subtle",
  danger: "win-btn-danger font-medium",
};

/** WinUI 3 标准按钮（4px 圆角，无夸张投影与光晕） */
export function Button({
  variant = "standard",
  loading = false,
  icon,
  size = "md",
  className,
  children,
  disabled,
  ...rest
}: ComponentProps<"button"> & {
  variant?: Variant;
  loading?: boolean;
  icon?: ReactNode;
  size?: "sm" | "md";
}) {
  const sizeCls = size === "sm" ? "h-[28px] px-2.5 text-[12px]" : "h-[32px] px-3.5 text-[13px]";
  return (
    <button
      type="button"
      disabled={disabled || loading}
      className={cx(
        "inline-flex cursor-pointer select-none items-center justify-center gap-1.5 whitespace-nowrap rounded-lg transition-colors duration-100",
        "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--accent)]",
        "disabled:cursor-not-allowed disabled:opacity-45",
        sizeCls,
        variantCls[variant],
        className,
      )}
      {...rest}
    >
      {loading ? <Spinner /> : icon}
      {children}
    </button>
  );
}

/** WinUI 3 原生 ToggleSwitch（40×20 胶囊 + 12px 圆点） */
export function ToggleSwitch({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label?: ReactNode;
  disabled?: boolean;
}) {
  return (
    <label className={cx("inline-flex cursor-pointer select-none items-center gap-2.5 text-[13px] text-[var(--text-primary)]", disabled && "cursor-not-allowed opacity-45")}>
      {label && <span className="text-[var(--text-secondary)]">{label}</span>}
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        className={cx(
          "relative inline-flex h-[20px] w-[40px] shrink-0 items-center rounded-full border transition-colors duration-150",
          "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--accent)]",
        )}
        style={{
          backgroundColor: checked ? "var(--accent)" : "transparent",
          borderColor: checked ? "transparent" : "var(--text-tertiary)",
        }}
      >
        <span
          className={cx(
            "inline-block h-[12px] w-[12px] rounded-full transition-transform duration-150",
            checked ? "translate-x-[23px]" : "translate-x-[3px]",
          )}
          style={{
            backgroundColor: checked ? "var(--on-accent)" : "var(--text-secondary)",
          }}
        />
      </button>
    </label>
  );
}

/** WinUI 3 极细进度条（3px 扁平轨道） */
export function ProgressBar({ ratio, tone = "info" }: { ratio: number; tone?: Tone }) {
  const pct = Math.max(0, Math.min(1, ratio)) * 100;
  return (
    <div className="h-[4px] w-full overflow-hidden rounded-full bg-[var(--border-divider)]">
      <div
        className="h-full rounded-full transition-all duration-300"
        style={{ width: `${pct}%`, backgroundColor: toneColorVar[tone] }}
      />
    </div>
  );
}

export function EmptyHint({ children }: { children: ReactNode }) {
  return <div className="py-7 text-center text-[13px] text-[var(--text-tertiary)]">{children}</div>;
}

export function DockButton({ icon, loading, disabled, className, children, ...props }: ComponentProps<"button"> & {
  icon?: ReactNode;
  loading?: boolean;
}) {
  return (
    <button {...props} type="button" className={cx("dock-btn", className)} disabled={disabled || loading} aria-busy={loading || undefined}>
      {(loading || icon) && <span className="dock-ico" aria-hidden="true">{loading ? <Spinner className="h-3.5 w-3.5" /> : icon}</span>}
      {children != null && <span>{children}</span>}
    </button>
  );
}

export function Kpi({ label, value, unit, onClick, expanded }: {
  label: string;
  value: ReactNode;
  unit?: string;
  onClick?: () => void;
  expanded?: boolean;
}) {
  const content = (
    <>
      <div className="kpi-label">{label}</div>
      <div className="kpi-val">{value}{unit && <span className="kpi-unit">{unit}</span>}</div>
    </>
  );
  return onClick
    ? <button type="button" className="kpi" aria-expanded={expanded} onClick={onClick}>{content}</button>
    : <div className="kpi">{content}</div>;
}
