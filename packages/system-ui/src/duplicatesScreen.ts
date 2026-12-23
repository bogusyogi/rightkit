import { createDuplicateReview, useDuplicateReview } from "./duplicateReview.js";
import { systemHost } from "./host.js";

const reviews = new WeakMap<object, ReturnType<typeof createDuplicateReview>>();

/** One review per host client, so results and pending moves survive view unmounts. */
function hostReview() {
  const client = systemHost().client;
  let review = reviews.get(client);
  if (!review) reviews.set(client, (review = createDuplicateReview(client)));
  return review;
}

/** The Duplicates screen's state and actions, over the host's duplicate review. */
export function useDuplicatesScreen() {
  return useDuplicateReview(hostReview());
}
