/** How long a message from the preview frame may be ahead of the click that caused it. */
export const ACTIVATION_WAIT_MS = 500;
const STEP_MS = 10;

type Activation = Pick<UserActivation, "isActive">;

/**
 * Whether the person just clicked. A page script can post link or devtools messages without a click,
 * so the message alone proves nothing. A click inside the cross-origin frame also activates this
 * window, but that news and the frame's message arrive separately: the message can come first.
 */
export async function userJustActed(
  activation: Activation | undefined = navigator.userActivation,
): Promise<boolean> {
  if (!activation) return true;
  for (let waited = 0; !activation.isActive; waited += STEP_MS) {
    if (waited >= ACTIVATION_WAIT_MS) return false;
    await new Promise((resolve) => setTimeout(resolve, STEP_MS));
  }
  return true;
}
