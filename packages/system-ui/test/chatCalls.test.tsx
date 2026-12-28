// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { applyCallUpdate, callGroups, useChatCalls, type CallCard, type ChatCallCatalog, type ChatCallClient } from "../src/chatCalls.js";
import { ChatCallPicker, type ChatCallWords } from "../src/views/ChatCallPicker.js";

afterEach(cleanup);

const session = { device: "desk", session_id: "aaaaaaaa-1", generation: 1, title: "Audit", provider: "Claude", account: "one", project: "", updatedMs: 1 };
const catalog: ChatCallCatalog = {
  sessions: [session, { ...session, session_id: "bbbbbbbb-2", updatedMs: 2 }],
  models: [{ provider: "Local", profile: "default", model: "m1", label: "Local model", account: "", unavailable: "revoked" }],
  agents: [{ agent_id: "oracle", revision: 3, name: "Oracle" }],
};
const client = () => ({ catalog: vi.fn(async () => catalog), call: vi.fn<ChatCallClient["call"]>() });

it("calls only for a chosen chip and the user's send", async () => {
  const host = client();
  const { result } = renderHook(() => useChatCalls({ client: host }));
  expect(host.catalog).not.toHaveBeenCalled();
  const pasted = "> @Audit · Claude, please run @Oracle";
  expect(await result.current.submit(pasted)).toEqual({ kind: "message", text: pasted, references: [] });

  await act(async () => result.current.openPicker());
  const [chats] = callGroups(catalog, "");
  act(() => result.current.choose(chats!.options[0]!, true));
  const referred = await result.current.submit("see that one");
  expect(referred).toMatchObject({ kind: "message", references: [{ kind: "reference", target: { session_id: "bbbbbbbb-2" } }] });
  expect(host.call).not.toHaveBeenCalled();

  act(() => result.current.choose(chats!.options[0]!, false));
  expect(host.call).not.toHaveBeenCalled();
  host.call.mockRejectedValueOnce(new Error("lost"));
  host.call.mockImplementationOnce(async (r) => ({ callId: r.callId, state: "queued" }));
  await act(async () => void (await result.current.submit("what did you find")));
  await act(async () => void (await result.current.submit("what did you find")));
  const [first, again] = host.call.mock.calls.map(([r]) => r);
  expect(first!.target).toEqual({ kind: "existing_session", device: "desk", session_id: "bbbbbbbb-2", generation: 1 });
  expect(again!.callId).toBe(first!.callId);
  expect(result.current.cards).toMatchObject([{ state: "queued", title: "Audit" }]);
  expect(result.current.chip).toBeNull();
});

it("refuses a chip whose chat changed instead of replacing it", async () => {
  const host = client();
  const { result } = renderHook(() => useChatCalls({ client: host }));
  await act(async () => result.current.openPicker());
  act(() => result.current.choose(callGroups(catalog, "")[0]!.options[0]!, false));
  host.catalog.mockResolvedValueOnce({ ...catalog, sessions: [{ ...session, session_id: "bbbbbbbb-2", generation: 2 }] });
  await act(async () => result.current.openPicker());
  expect(await result.current.submit("hi")).toEqual({ kind: "refused", reason: "changed" });
  expect(host.call).not.toHaveBeenCalled();
});

it.each(["refused", "expired"] as const)("keeps the chip and says so when the call is answered %s", async (state) => {
  const host = client();
  const { result } = renderHook(() => useChatCalls({ client: host }));
  await act(async () => result.current.openPicker());
  act(() => result.current.choose(callGroups(catalog, "")[0]!.options[0]!, false));
  host.call.mockImplementation(async (r) => ({ callId: r.callId, state, body: "why" }));
  let outcome: unknown;
  await act(async () => void (outcome = await result.current.submit("my words")));
  const [sent] = host.call.mock.calls[0]!;
  expect(outcome).toEqual({ kind: "not_taken", callId: sent.callId, state });
  expect(result.current.chip).toMatchObject({ title: "Audit" });
  expect(result.current.cards).toMatchObject([{ state, body: "why" }]);
  await act(async () => void (await result.current.submit("my words")));
  expect(host.call.mock.calls[1]![0].callId).not.toBe(sent.callId);
});

it("keeps a reply on its own card", () => {
  const card: CallCard = { callId: "a", action: "run", target: { kind: "registered_agent", agent_id: "oracle", revision: 3 }, title: "Oracle", details: [], state: "expired", body: null };
  expect(applyCallUpdate(card, { callId: "b", state: "replied", body: "no" })).toBe(card);
  const replied = applyCallUpdate(card, { callId: "a", state: "replied", body: "yes" });
  expect(replied).toMatchObject({ state: "replied", body: "yes" });
  expect(applyCallUpdate(replied, { callId: "a", state: "queued" })).toBe(replied);
});

it("is chosen from the keyboard, telling same-title chats apart", () => {
  const onChoose = vi.fn();
  const onClose = vi.fn();
  const words: ChatCallWords = {
    search: "Call", referenceOnly: "Reference only", loading: "Loading", noMatches: "None", remove: "Remove",
    groups: { chats: "Chats", models: "Models", agents: "Bots & Agents" },
    actions: { continue: "Continue existing", start: "Start new", run: "Run agent" },
    states: { sending: "", queued: "", picked_up: "", replied: "", refused: "", expired: "", unknown: "" },
  };
  render(<ChatCallPicker catalog={catalog} loadError={null} words={words} onChoose={onChoose} onClose={onClose} />);
  const box = screen.getByRole("combobox");
  const rows = screen.getAllByRole("option").map((row) => row.textContent);
  expect(rows[0]).toContain("bbbbbbbb");
  expect(rows[1]).toContain("aaaaaaaa");
  for (const key of ["ArrowDown", "ArrowDown", "Enter"]) fireEvent.keyDown(box, { key });
  expect(onChoose).not.toHaveBeenCalled();
  fireEvent.keyDown(box, { key: "ArrowDown" });
  fireEvent.keyDown(box, { key: "Enter" });
  expect(onChoose).toHaveBeenCalledWith(expect.objectContaining({ target: { kind: "registered_agent", agent_id: "oracle", revision: 3 } }), false);
  fireEvent.keyDown(box, { key: "Escape" });
  expect(onClose).toHaveBeenCalled();
});
