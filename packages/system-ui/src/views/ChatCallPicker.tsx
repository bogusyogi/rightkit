// The `@` picker of the chat composer, the chip a choice makes and the card its result returns to. Markup and
// keyboard only: the host passes every word and styles the class names.
import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { callGroups, type CallAction, type CallCard, type CallChip, type CallGroup, type CallOption, type CallState, type ChatCallCatalog } from "../chatCalls.js";

export interface ChatCallWords {
  search: string;
  referenceOnly: string;
  loading: string;
  noMatches: string;
  remove: string;
  groups: Record<CallGroup, string>;
  actions: Record<CallAction, string>;
  states: Record<CallState, string>;
}

/** Whether this key in the composer should open the picker: an `@` typed where a word starts. Pasting is no key. */
export function opensCallPicker(e: { key: string; nativeEvent: { isComposing?: boolean }; currentTarget: { value: string; selectionStart: number | null } }): boolean {
  if (e.key !== "@" || e.nativeEvent.isComposing) return false;
  const at = e.currentTarget.selectionStart ?? e.currentTarget.value.length;
  return at === 0 || /\s/.test(e.currentTarget.value.charAt(at - 1));
}

export function ChatCallPicker({ catalog, loadError, words, onChoose, onClose }: {
  catalog: ChatCallCatalog | null;
  loadError: string | null;
  words: ChatCallWords;
  onChoose: (option: CallOption, reference: boolean) => void;
  /** `typed` is an `@` meant as text, typed again into the empty search, for the host to put in the composer. */
  onClose: (typed?: "@") => void;
}): ReactElement {
  const id = useId();
  const [query, setQuery] = useState("");
  const [reference, setReference] = useState(false);
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  const groups = catalog ? callGroups(catalog, query) : [];
  const options = groups.flatMap((g) => g.options);
  const current = Math.min(active, Math.max(0, options.length - 1));
  const optionId = (at: number) => `${id}-${at}`;
  useEffect(() => document.getElementById(optionId(current))?.scrollIntoView?.({ block: "nearest" }), [current]);

  const choose = (chosen: CallOption | undefined) => {
    if (chosen && chosen.unavailable === null) onChoose(chosen, reference);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return;
    const count = options.length;
    if (e.key === "@" && query === "") onClose("@");
    else if (e.key === "ArrowDown" && count) setActive((current + 1) % count);
    else if (e.key === "ArrowUp" && count) setActive((current + count - 1) % count);
    else if (e.key === "Enter" && !e.metaKey && !e.ctrlKey) choose(options[current]);
    else return;
    e.preventDefault();
  };

  let at = 0;
  return (
    <div className="rk-call-picker" onKeyDown={(e) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    }}>
      <input ref={input} role="combobox" aria-label={words.search} aria-expanded="true" aria-controls={`${id}-list`} aria-autocomplete="list"
        aria-activedescendant={options.length ? optionId(current) : undefined} value={query} onKeyDown={onKeyDown}
        onChange={(e) => {
          setQuery(e.target.value);
          setActive(0);
        }} />
      <label>
        <input type="checkbox" checked={reference} onChange={(e) => setReference(e.target.checked)} />
        {words.referenceOnly}
      </label>
      <div role="listbox" id={`${id}-list`} aria-label={words.search}>
        {groups.map((g) => (
          <div role="group" key={g.group} aria-labelledby={`${id}-${g.group}`}>
            <div role="presentation" id={`${id}-${g.group}`}>{words.groups[g.group]}</div>
            {g.options.map((o) => {
              const index = at++;
              return (
                <div role="option" key={o.key} id={optionId(index)} aria-selected={index === current} aria-disabled={o.unavailable !== null}
                  onMouseDown={(e) => e.preventDefault()} onClick={() => choose(o)}>
                  <span>{o.title}</span>
                  <span>{o.details.join(" · ")}</span>
                  <span>{o.unavailable ?? (reference ? words.referenceOnly : words.actions[o.action])}</span>
                </div>
              );
            })}
          </div>
        ))}
      </div>
      {loadError ? <div role="alert">{loadError}</div>
        : !catalog ? <div role="status">{words.loading}</div>
          : !options.length ? <div role="status">{words.noMatches}</div> : null}
    </div>
  );
}

export function ChatCallChip({ chip, words, onRemove }: { chip: CallChip; words: ChatCallWords; onRemove: () => void }): ReactElement {
  return (
    <span className="rk-call-chip">
      <span>{chip.reference ? words.referenceOnly : words.actions[chip.action]}</span>
      <span>{[chip.title, ...chip.details].join(" · ")}</span>
      <button type="button" aria-label={words.remove} onClick={onRemove}>×</button>
    </span>
  );
}

/** A call's origin card: who was asked, how it stands and the reply, shown as plain text. */
export function ChatCallCard({ card, words }: { card: CallCard; words: ChatCallWords }): ReactElement {
  return (
    <article className="rk-call-card" aria-label={[words.actions[card.action], card.title, ...card.details].join(" · ")}>
      <header>{[card.title, ...card.details].join(" · ")}</header>
      <div role="status">{words.states[card.state]}</div>
      {card.body ? <div>{card.body}</div> : null}
    </article>
  );
}
