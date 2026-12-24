// A confirm dialog answers true only when the user presses OK.
import test from "node:test";
import assert from "node:assert/strict";

test("confirmDialog is true only for OK", async () => {
  const { setDialogHandler, confirmDialog } = await import("../src/hooks/dialog");
  setDialogHandler(async (cfg) => (cfg.message === "Replace it?" ? "ok" : null));
  try {
    assert.equal(await confirmDialog("Replace it?"), true);
    assert.equal(await confirmDialog("Keep it?"), false);
  } finally {
    setDialogHandler(null);
  }
});
