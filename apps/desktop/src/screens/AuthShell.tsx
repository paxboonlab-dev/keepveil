import type { ReactNode } from 'react';
import { isMac } from '../lib/platform';
import { cx } from '../lib/utils';

/**
 * Centered column shared by unlock / first-run / create screens: a logo mark
 * and heading sit above a soft floating card; quiet actions go below it.
 */
export function AuthShell({
  children,
  width = 'max-w-[380px]',
  header,
  footer,
  toolbar,
}: {
  children: ReactNode;
  width?: string;
  header?: ReactNode;
  footer?: ReactNode;
  /** Controls shown in the title-bar strip, right of the macOS traffic lights. */
  toolbar?: ReactNode;
}) {
  return (
    <div className="flex h-full flex-col bg-bg">
      <div data-tauri-drag-region className={cx('flex h-toolbar shrink-0 items-center', isMac ? 'pl-[96px]' : 'pl-4')}>
        {toolbar}
      </div>
      <div className="flex flex-1 overflow-y-auto px-6 pb-toolbar">
        <div className={cx('m-auto flex w-full flex-col items-center py-6', width)}>
          {header && <div className="mb-6 flex flex-col items-center text-center">{header}</div>}
          <div className="w-full rounded-3xl bg-surface p-6 shadow-card">{children}</div>
          {footer && <div className="mt-4 w-full">{footer}</div>}
        </div>
      </div>
    </div>
  );
}

export function VaultLogo({ size = 48 }: { size?: number }) {
  return (
    <div
      className="flex items-center justify-center text-accent-fg"
      style={{
        width: size,
        height: size,
        borderRadius: size * 0.24,
        background: 'linear-gradient(160deg, color-mix(in srgb, var(--c-accent) 78%, white) 0%, var(--c-accent) 55%, color-mix(in srgb, var(--c-accent) 82%, black) 100%)',
        boxShadow: '0 6px 18px color-mix(in srgb, var(--c-accent) 35%, transparent), inset 0 1px 0 rgba(255,255,255,0.25)',
      }}
    >
      <svg width={size} height={size} viewBox="0 0 100 100" fill="none">
        <g transform="rotate(-13 45.1 45.5)">
          <rect
            x="21.9"
            y="22.3"
            width="46.4"
            height="46.4"
            rx="11.4"
            fill="#FFFFFF"
            fillOpacity="0.34"
            stroke="#FFFFFF"
            strokeOpacity="0.55"
            strokeWidth="1.1"
          />
        </g>
        <rect x="29.7" y="29.7" width="46.4" height="46.4" rx="11.6" fill="#FFFFFF" />
        <circle cx="52.9" cy="48.7" r="5.4" fill="var(--c-accent)" />
        <path
          d="M50.2 52.5 L48.9 62.5 Q48.7 64.3 50.5 64.3 L55.3 64.3 Q57.1 64.3 56.9 62.5 L55.6 52.5 Z"
          fill="var(--c-accent)"
        />
      </svg>
    </div>
  );
}
