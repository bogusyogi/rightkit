import type { ButtonHTMLAttributes, HTMLAttributes, ReactNode } from "react";
import { cx } from "./ui.js";

/*
 * Conversation-first building blocks shared by the suite's desktop apps (Pulse/Prana, CodeRight): a centred reading
 * column, a day marker, the person's message as a right-aligned bubble, a collapsible "worked for" disclosure, a
 * changed-files card and the pill composer with its meta row. They carry layout and look only (classes `rk-chat*`,
 * `rk-worked*`, `rk-change-card*`, `rk-composer*`); content, wording and behaviour stay the app's.
 */

/** The centred reading column (`--rk-chat-measure`, default 732px). */
export function ChatColumn({ className, children, ...rest }: HTMLAttributes<HTMLDivElement>) {
  return (
    <div className={cx("rk-chat", className)} {...rest}>
      {children}
    </div>
  );
}

/** A centred day or time marker between turns. */
export function ChatDay({ className, children, ...rest }: HTMLAttributes<HTMLDivElement>) {
  return (
    <div role="separator" className={cx("rk-chat__day", className)} {...rest}>
      {children}
    </div>
  );
}

/** The person's own message: a right-aligned bubble with a tucked bottom-right corner. */
export function ChatBubble({ className, children, ...rest }: HTMLAttributes<HTMLDivElement>) {
  return (
    <div className={cx("rk-chat__bubble", className)} {...rest}>
      {children}
    </div>
  );
}

export interface WorkedForProps {
  /** The closed line, for example "Worked for 38s". */
  summary: ReactNode;
  /** What the work was: steps, tool calls, files read. */
  children?: ReactNode;
  defaultOpen?: boolean;
  open?: boolean;
  onToggle?: (open: boolean) => void;
  className?: string;
}

/** A quiet disclosure that folds an agent's working steps under one line. */
export function WorkedFor({ summary, children, defaultOpen, open, onToggle, className }: WorkedForProps) {
  return (
    <details
      className={cx("rk-worked", className)}
      open={open ?? defaultOpen}
      onToggle={onToggle ? (event) => onToggle((event.currentTarget as HTMLDetailsElement).open) : undefined}
    >
      <summary className="rk-worked__summary">
        <svg className="rk-worked__caret" viewBox="0 0 10 10" width="9" height="9" aria-hidden="true" focusable="false">
          <path d="M3 1.5 7.5 5 3 8.5z" fill="currentColor" />
        </svg>
        {summary}
      </summary>
      {children ? <div className="rk-worked__body">{children}</div> : null}
    </details>
  );
}

export interface ChangeCardProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "type" | "children"> {
  /** The card's text, for example "3 files changed". */
  label: ReactNode;
  added?: number;
  removed?: number;
  /** Leading glyph; a file-diff icon by default. */
  icon?: ReactNode;
}

const FileDiffGlyph = () => (
  <svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
    <path d="M9.5 1.75H4.25a1 1 0 0 0-1 1v10.5a1 1 0 0 0 1 1h7.5a1 1 0 0 0 1-1V5z" />
    <path d="M9.5 1.75V5h3.25M8 6.75v3.5M6.25 8.5h3.5M6.25 12h3.5" />
  </svg>
);

const ChevronGlyph = () => (
  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
    <path d="m6 3.5 4.5 4.5L6 12.5" />
  </svg>
);

/** A button card that opens a turn's changes: icon, label, `+added` and `−removed`, chevron. */
export function ChangeCard({ label, added, removed, icon, className, ...rest }: ChangeCardProps) {
  return (
    <button type="button" className={cx("rk-change-card", className)} {...rest}>
      <span className="rk-change-card__icon">{icon ?? <FileDiffGlyph />}</span>
      <span className="rk-change-card__label">{label}</span>
      {added !== undefined ? <span className="rk-change-card__add">+{added}</span> : null}
      {removed !== undefined ? <span className="rk-change-card__del">−{removed}</span> : null}
      <span className="rk-change-card__chevron">
        <ChevronGlyph />
      </span>
    </button>
  );
}

export interface ComposerShellProps extends Omit<HTMLAttributes<HTMLDivElement>, "children"> {
  /** The row above the pill: branch, permission mode, account; `metaEnd` sits on its right (the model picker). */
  meta?: ReactNode;
  metaEnd?: ReactNode;
  /** Before the input inside the pill (attach). */
  leading?: ReactNode;
  /** After the input inside the pill (dictation, send). */
  trailing?: ReactNode;
  /** Above the pill row inside the pill: attachments, a queued-message strip. */
  top?: ReactNode;
  /** The input itself (textarea or editor). */
  children: ReactNode;
}

/** The pill composer: a meta row above a rounded field that holds attach, input and send. */
export function ComposerShell({ meta, metaEnd, leading, trailing, top, children, className, ...rest }: ComposerShellProps) {
  return (
    <div className={cx("rk-composer", className)} {...rest}>
      {meta || metaEnd ? (
        <div className="rk-composer__meta">
          {meta}
          {metaEnd ? <div className="rk-composer__meta-end">{metaEnd}</div> : null}
        </div>
      ) : null}
      <div className="rk-composer__pill">
        {top ? <div className="rk-composer__top">{top}</div> : null}
        <div className="rk-composer__row">
          {leading}
          <div className="rk-composer__input">{children}</div>
          {trailing}
        </div>
      </div>
    </div>
  );
}

export interface MetaChipProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "type"> {
  icon?: ReactNode;
}

/** A quiet text button for the composer's meta row (branch, mode, model). */
export function MetaChip({ icon, className, children, ...rest }: MetaChipProps) {
  return (
    <button type="button" className={cx("rk-meta-chip", className)} {...rest}>
      {icon}
      {children}
    </button>
  );
}

export interface SendButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "type" | "aria-label"> {
  /** Accessible name, for example "Send". */
  label: string;
  type?: "button" | "submit";
}

const ArrowUpGlyph = () => (
  <svg viewBox="0 0 16 16" width="17" height="17" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
    <path d="M8 13V3M3.5 7.5 8 3l4.5 4.5" />
  </svg>
);

/** The round send button at the end of the pill. */
export function SendButton({ label, type = "button", className, children, ...rest }: SendButtonProps) {
  return (
    <button type={type} aria-label={label} title={label} className={cx("rk-send", className)} {...rest}>
      {children ?? <ArrowUpGlyph />}
    </button>
  );
}
