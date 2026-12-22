import type { FullDetailState } from "./imageFullDetail.js";

/**
 * Progress and failure for the full-size picture. Shown above the stage only while loading or after
 * a failure. A failure offers a retry; edit tools stay locked until the picture is ready.
 */
export function FullDetailBar({
  state,
  onRetry,
}: {
  state: FullDetailState;
  onRetry: () => void;
}) {
  if (state.status === "loading") {
    return (
      <div role="status" style={{ padding: "4px 8px", textAlign: "center", fontSize: 12 }}>
        Loading the full-size picture…
      </div>
    );
  }
  if (state.status === "failed") {
    return (
      <div
        role="alert"
        style={{ padding: "4px 8px", textAlign: "center", fontSize: 12, display: "flex", gap: 8, justifyContent: "center", alignItems: "center" }}
      >
        <span>The full-size picture could not be loaded. {state.message}</span>
        <button type="button" className="rk-iv-btn" onClick={onRetry}>
          Try again
        </button>
      </div>
    );
  }
  return null;
}
