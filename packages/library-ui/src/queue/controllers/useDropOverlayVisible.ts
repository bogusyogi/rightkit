import { useEffect, useState } from "react";
import { nextDropOverlayVisible } from "../lib/dropOverlay.js";
import { getCurrentWebview } from "../lib/ipc/index.js";

/**
 * Whether the window-wide drop hint shows. It follows Tauri's native drag-drop events: with those
 * on, the WebView on Windows never delivers the HTML5 ones.
 */
export function useDropOverlayVisible(): boolean {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const unlisten = getCurrentWebview().onDragDropEvent((event) => {
      setVisible((current) => nextDropOverlayVisible(current, event.payload.type));
    });
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);
  return visible;
}
