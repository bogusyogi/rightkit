import { hostAppName } from "../../appName.js";
import type { ReactNode } from "react";
import { FusedTitlebar, PageTab } from "@rightkit/react-shell/react";
import type { WindowControlAdapter, WindowControlLabels } from "@rightkit/platform-ui";
import type { AppShellHeaderProps } from "./types.js";
import Icon from "../Icon.js";

export default function AppShellHeader({
  headerTitle,
  headerSubtitle,
  status,
  health,
  onRetryEngine,
  headerActions,
  tools,
  railToggle,
  windowHeader,
  headerWidth,
  flush,
  windowControls,
  windowControlLabels,
  tabActions,
}: AppShellHeaderProps & {
  tabActions?: ReactNode;
  railToggle?: ReactNode;
  windowHeader: ReactNode;
  headerWidth?: number | string;
  flush: boolean;
  windowControls?: WindowControlAdapter;
  windowControlLabels?: WindowControlLabels;
}) {
  const normalizedStatus = status.trim().toLowerCase();
  const engineConnected = health?.ok === true;
  const statusDotClass = health?.ok ? "bg-accent-2" : "bg-danger";
  const engineStarting =
    normalizedStatus.includes("starting") || normalizedStatus.includes("connecting");
  const engineStale = normalizedStatus.includes("stale");
  const engineState = engineConnected ? null : engineStarting ? (
    <span
      title="Engine is starting"
      className="inline-flex h-6 flex-none items-center gap-1.5 rounded-[7px] bg-cream px-2 text-[11.5px] font-medium text-warning"
    >
      <span className="h-[6px] w-[6px] rounded-full bg-warning" />
      <span>Starting engine</span>
    </span>
  ) : engineStale ? (
    <button
      type="button"
      aria-label="Stale data: reconnect engine"
      title={status}
      className="inline-flex h-6 flex-none items-center gap-1.5 rounded-[7px] border-0 bg-cream px-2 text-[11.5px] font-medium text-warning cursor-pointer hover:bg-cream"
      onClick={() => onRetryEngine?.()}
    >
      <span className="h-[6px] w-[6px] rounded-full bg-warning" />
      <Icon name="refresh" size={11} />
      <span>Stale data</span>
    </button>
  ) : (
    <button
      type="button"
      aria-label="Retry engine"
      title={status}
      className="cr-control-pill inline-flex h-6 flex-none items-center gap-1.5 rounded-[7px] border-0 bg-rose px-2 text-[11.5px] font-medium text-danger cursor-pointer hover:bg-rose"
      onClick={() => onRetryEngine?.()}
    >
      <span className={`h-[6px] w-[6px] rounded-full ${statusDotClass}`} />
      <Icon name="refresh" size={11} />
      <span className="max-[960px]:hidden">Retry engine</span>
    </button>
  );
  return (
    <section aria-label={`${hostAppName()} window controls`} className="contents">
      <FusedTitlebar
        header={windowHeader}
        headerWidth={headerWidth}
        flush={flush}
        windowControls={windowControls}
        windowControlLabels={windowControlLabels}
        className="select-none"
        actions={
          <div className="flex items-center gap-1 text-[13px]">
            {headerActions}
            {tools}
            {railToggle}
          </div>
        }
      >
        <PageTab
          icon={<Icon name="chat" size={16} />}
          trailing={
            <>
              {headerSubtitle ? (
                <span
                  className="max-w-[140px] flex-none truncate rounded-[7px] bg-mist px-2 py-[3px] text-[11.5px] font-medium text-text-3 max-[960px]:hidden"
                  title={headerSubtitle}
                >
                  {headerSubtitle.split(/[\\/]/).filter(Boolean).pop() ?? headerSubtitle}
                </span>
              ) : null}
              {engineState}
              {tabActions}
            </>
          }
          level={2}
        >
          <span className="block min-w-0 max-w-[38vw] truncate">{headerTitle}</span>
        </PageTab>
      </FusedTitlebar>
    </section>
  );
}
