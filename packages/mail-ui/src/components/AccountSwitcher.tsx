// The account switcher — a 40px-tall control (avatar + caret) with a popover
// listing accounts + per-account notification mute. Lives at the right edge of
// each app's top bar (mail top bar, Drive/Calendar/Contacts bars) so switching
// accounts is reachable everywhere without crowding the titlebar. Self-contained:
// the behaviour is useAccountSwitcher, so it takes no props.
import Icon from "./Icons.js";
import { memo, useRef } from "react";
import { Button, IconButton, Popover } from "@rightkit/react-shell/react";
import { useAccountSwitcher } from "../models/useAccountSwitcher.js";

export const AccountSwitcher = memo(function AccountSwitcher() {
  const switcher = useAccountSwitcher();
  const { active } = switcher;

  // Popover ignores outside presses on its anchor, so the pill's own toggle handler runs on a second press.
  const pillRef = useRef<HTMLButtonElement>(null);

  return (
    <div className="switch-wrap acct-switcher">
      <Button variant="ghost"
        ref={pillRef}
        className="acct-pill"
        onClick={switcher.toggle}
        disabled={switcher.disabled}
        title={active?.name ?? "No account"}
      >
        {active ? (
          <span className="avatar sm" style={{ background: active.color }}>{active.initial}</span>
        ) : (
          <span className="avatar sm avatar-empty">+</span>
        )}
        <span className="acct-pill-name">{active?.name ?? "No account"}</span>
        <Icon name="chevron-down" size={14} className="acct-caret" />
      </Button>
      {switcher.open && (
        <Popover anchor={pillRef.current} onClose={switcher.close} label="Accounts" placement="bottom-end" width={300}>
            {switcher.accounts.map((a) => (
              <div className={`switch-item ${a.active ? "active" : ""}`} key={a.id}>
                <Button variant="ghost"
                  type="button"
                  className="switch-pick"
                  style={{ display: "flex", alignItems: "center", gap: "inherit", flex: "1 1 auto", minWidth: 0, padding: 0, border: 0, background: "none", color: "inherit", font: "inherit", textAlign: "left", cursor: "pointer" }}
                  onClick={a.pick}
                >
                  <span className="avatar sm" style={{ background: a.color }}>{a.initial}</span>
                  <span className="si-name">{a.id}</span>
                </Button>
                {a.error ? (
                  <span className="acct-err" title={a.error}>⚠</span>
                ) : (
                  a.unread > 0 && <span className="badge">{a.unread}</span>
                )}
                <IconButton label={a.muted ? "Unmute notifications" : "Mute notifications"}
                  className={`notif-bell ${a.muted ? "muted" : ""}`}
                  aria-label={a.muted ? "Unmute notifications" : "Mute notifications"}
                  onClick={(e) => {
                    e.stopPropagation();
                    a.toggleMute();
                  }}
                >
                  <Icon name={a.muted ? "bell-off" : "bell"} size={14} />
                </IconButton>
              </div>
            ))}
        </Popover>
      )}
    </div>
  );
});
