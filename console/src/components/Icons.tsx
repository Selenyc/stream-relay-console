// Windows 11 Fluent System Icons 风格精简线框图标（24×24 viewBox，1.55 干净均一描边）
import type { ReactNode, SVGProps } from "react";

type P = SVGProps<SVGSVGElement> & { size?: number };

function Base({ size = 16, children, ...rest }: P & { children: ReactNode }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...rest}
    >
      {children}
    </svg>
  );
}

export const IconHome = (p: P) => (
  <Base {...p}>
    <path d="M3.5 10.8 12 4l8.5 6.8" />
    <path d="M5.5 9.5v9a1.5 1.5 0 0 0 1.5 1.5h10a1.5 1.5 0 0 0 1.5-1.5v-9" />
    <path d="M9.5 20v-5.5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1V20" />
  </Base>
);

export const IconCloud = (p: P) => (
  <Base {...p}>
    <path d="M7 18.5h10.2a4 4 0 0 0 .7-7.94A6 6 0 0 0 6.3 9.2a4.5 4.5 0 0 0 .7 9.3Z" />
  </Base>
);

export const IconLogs = (p: P) => (
  <Base {...p}>
    <rect x="4" y="4" width="16" height="16" rx="2.5" />
    <path d="m8 9.5 2.5 2.5L8 14.5M13 14.5h3.5" />
  </Base>
);

export const IconChevronDown = (p: P) => (
  <Base {...p}>
    <path d="m6.5 9.5 5.5 5.5 5.5-5.5" />
  </Base>
);

export const IconChevronRight = (p: P) => (
  <Base {...p}>
    <path d="m9.5 6.5 5.5 5.5-5.5 5.5" />
  </Base>
);

export const IconSun = (p: P) => (
  <Base {...p}>
    <circle cx="12" cy="12" r="4" />
    <path d="M12 3.5v2M12 18.5v2M3.5 12h2M18.5 12h2M5.9 5.9l1.4 1.4M16.7 16.7l1.4 1.4M18.1 5.9l-1.4 1.4M7.3 16.7l-1.4 1.4" />
  </Base>
);

export const IconMoon = (p: P) => (
  <Base {...p}>
    <path d="M19.5 14.5A7.5 7.5 0 0 1 9.5 4.5a7.5 7.5 0 1 0 10 10Z" />
  </Base>
);

export const IconPlay = (p: P) => (
  <Base {...p}>
    <path d="M7.5 5.8v12.4a.9.9 0 0 0 1.38.76l10-6.2a.9.9 0 0 0 0-1.52l-10-6.2a.9.9 0 0 0-1.38.76Z" fill="currentColor" stroke="none" />
  </Base>
);

export const IconStop = (p: P) => (
  <Base {...p}>
    <rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="currentColor" stroke="none" />
  </Base>
);

export const IconRefresh = (p: P) => (
  <Base {...p}>
    <path d="M20 11a8 8 0 0 0-14.8-3.8M4 4.2v4h4M4 13a8 8 0 0 0 14.8 3.8M20 19.8v-4h-4" />
  </Base>
);

export const IconExternal = (p: P) => (
  <Base {...p}>
    <path d="M14.5 4.5h5v5M19.5 4.5l-8.5 8.5M17.5 13.5v4a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2h4" />
  </Base>
);

export const IconShield = (p: P) => (
  <Base {...p}>
    <path d="M12 3 5 6v5c0 4.5 3 8.2 7 10 4-1.8 7-5.5 7-10V6Z" />
    <path d="m9.2 12 2 2 3.8-4" />
  </Base>
);

export const IconCopy = (p: P) => (
  <Base {...p}>
    <rect x="9" y="9" width="11" height="11" rx="2" />
    <path d="M5 15V6.5A2.5 2.5 0 0 1 7.5 4H16" />
  </Base>
);

export const IconSearch = (p: P) => (
  <Base {...p}>
    <circle cx="11" cy="11" r="6.5" />
    <path d="m20 20-4-4" />
  </Base>
);

export const IconCheck = (p: P) => (
  <Base {...p}>
    <path d="m5.5 12.5 4.2 4.2L18.5 7.5" />
  </Base>
);

export const IconX = (p: P) => (
  <Base {...p}>
    <path d="M6.5 6.5 17.5 17.5M17.5 6.5 6.5 17.5" />
  </Base>
);

export const IconAlert = (p: P) => (
  <Base {...p}>
    <path d="M12 4 2.9 19.4a1 1 0 0 0 .86 1.5h16.48a1 1 0 0 0 .86-1.5Z" />
    <path d="M12 10v4.3M12 17.4v.01" />
  </Base>
);

export const IconInfo = (p: P) => (
  <Base {...p}>
    <circle cx="12" cy="12" r="9" />
    <path d="M12 11v5M12 8v.01" />
  </Base>
);

export const IconGauge = (p: P) => (
  <Base {...p}>
    <path d="M4.5 17.5a8.5 8.5 0 1 1 15 0" />
    <path d="m12 13.2 4-4" />
    <circle cx="12" cy="13.5" r="1.2" fill="currentColor" stroke="none" />
  </Base>
);

export const IconServer = (p: P) => (
  <Base {...p}>
    <rect x="3.5" y="4" width="17" height="6.5" rx="1.8" />
    <rect x="3.5" y="13.5" width="17" height="6.5" rx="1.8" />
    <path d="M7.5 7.25h.01M7.5 16.75h.01" />
  </Base>
);

export const IconNetwork = (p: P) => (
  <Base {...p}>
    <circle cx="12" cy="5" r="2" />
    <circle cx="5" cy="19" r="2" />
    <circle cx="19" cy="19" r="2" />
    <path d="M12 7v4M12 11l-6 6M12 11l6 6" />
  </Base>
);

export const IconMonitor = (p: P) => (
  <Base {...p}>
    <rect x="3" y="4" width="18" height="12" rx="2" />
    <path d="M8.5 20h7M12 16v4" />
  </Base>
);

export const IconPhone = (p: P) => (
  <Base {...p}>
    <rect x="7" y="3" width="10" height="18" rx="2" />
    <path d="M11 17.5h2" />
  </Base>
);

export const IconPulse = (p: P) => (
  <Base {...p}>
    <path d="M3 12h3.8l2.4-6 3.8 12 2.4-6H21" />
  </Base>
);

export const IconDatabase = (p: P) => (
  <Base {...p}>
    <ellipse cx="12" cy="6" rx="7" ry="2.5" />
    <path d="M5 6v12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5V6M5 12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5" />
  </Base>
);

export const IconSliders = (p: P) => (
  <Base {...p}>
    <path d="M4 7h10M18 7h2M4 17h4M12 17h8" />
    <circle cx="16" cy="7" r="2" />
    <circle cx="10" cy="17" r="2" />
  </Base>
);
