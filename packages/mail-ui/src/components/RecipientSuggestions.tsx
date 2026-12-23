// The packaged compose view's suggestion dropdown, over the model's suggestion list.
import { Button } from "@rightkit/react-shell/react";
import Icon from "./Icons.js";
import type { RecipientSuggestion } from "../models/useComposeModel.js";

export function renderRecipientSuggestions(suggestions: RecipientSuggestion[] | null) {
  if (!suggestions) return null;
  return (
    <div className="recip-suggest">
      {suggestions.map((s) => (
        <Button variant="ghost"
          key={s.key}
          className={`recip-item ${s.active ? "active" : ""}`}
          onMouseEnter={s.highlight}
          onMouseDown={s.pick}
        >
          {s.kind === "group" ? (
            <span className="recip-photo recip-init" style={{ background: "var(--muted-2)" }}>
              <Icon name="tag" size={13} />
            </span>
          ) : s.photoUrl ? (
            <img className="recip-photo" src={s.photoUrl} alt="" />
          ) : (
            <span className="recip-photo recip-init" style={{ background: s.avatarColor }}>
              {s.initial}
            </span>
          )}
          <span className="recip-name">{s.name}</span>
          <span className="recip-email">{s.kind === "group" ? `${s.memberCount} people` : s.email}</span>
        </Button>
      ))}
    </div>
  );
}
