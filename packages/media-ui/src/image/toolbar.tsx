import type { ReactNode } from "react";
// Minimal brand-neutral toolbar primitives replacing app-specific shells.
export function TBtn({
  round,
  active,
  disabled,
  bold,
  width,
  onRun,
  title,
  label,
  icon,
  named,
}: {
  round?: boolean;
  active?: boolean;
  disabled?: boolean;
  bold?: boolean;
  width?: number;
  onRun: () => void;
  title: string;
  label: string;
  icon?: ReactNode;
  /** Show the name beside the icon. */
  named?: boolean;
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      aria-pressed={active}
      disabled={disabled}
      // Same activation contract as ViewRight's TBtn: any mouse button acts on
      // mousedown with preventDefault so focus (and any selection) stays where it was.
      onMouseDown={
        disabled
          ? undefined
          : (event) => {
              event.preventDefault();
              event.stopPropagation();
              onRun();
            }
      }
      // A pointer click (detail > 0) always follows the mousedown above, which already
      // ran onRun. Keyboard Enter/Space and assistive-tech click() report detail === 0
      // and have no mousedown, so they run here.
      onClick={
        disabled
          ? undefined
          : (event) => {
              if (event.detail > 0) return;
              onRun();
            }
      }
      className={`rk-iv-btn${round ? " rk-iv-btn-round" : ""}${icon ? " rk-iv-btn-icon" : ""}${named ? " rk-iv-btn-named" : ""}`}
      style={{
        width: icon ? (named ? undefined : "var(--rk-iv-btn-size, 28px)") : width,
        padding: icon && !named ? 0 : undefined,
        fontWeight: bold ? 700 : undefined,
      }}
      data-active={active || undefined}
    >
      {icon}
      {(!icon || named) && label}
    </button>
  );
}

export function Sep() {
  return <span className="rk-iv-sep" aria-hidden="true" />;
}
