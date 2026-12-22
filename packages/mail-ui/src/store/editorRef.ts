// Shared handle to the live TipTap compose editor (was an App-local `useRef`). ComposeView owns
// the editor while ReaderView / DriveView can insert into it. Mutating `.current` does not
// trigger re-renders — exactly ref semantics.
import type { ComposeEditorHandle } from "../models/useComposeEditor.js";

export const composeEditorRef: { current: ComposeEditorHandle | null } = { current: null };
