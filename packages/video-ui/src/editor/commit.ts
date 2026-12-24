/** One edit through the session, with the model re-read afterwards whether or not it landed. */
import type { EditAction } from "./actions.js";
import { errorText, type EditSession } from "./adapter.js";

export async function applyEdit(
  session: EditSession,
  actions: EditAction | EditAction[],
  label: string,
  onCommitted: () => void,
  onError: (message: string) => void,
): Promise<void> {
  try {
    await session.apply(actions, label);
    onCommitted();
  } catch (e) {
    onError(errorText(e));
    onCommitted();
  }
}
