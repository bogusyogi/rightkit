export function gatewayChannelReadiness(state: string): "pass" | "warn" | "block" {
  if (state === "ready") return "pass";
  return state === "notConfigured" || state === "blocked" ? "block" : "warn";
}

const CHANNEL_NOTES_SHOWN = 2;
const CHANNEL_DELIVERIES_SHOWN = 3;

/** The notes and deliveries a channel row shows. */
export function remoteChannelPreview<Note, Delivery>(channel: {
  notes: readonly Note[];
  recentDeliveries: readonly Delivery[];
}) {
  return {
    notes: channel.notes.slice(0, CHANNEL_NOTES_SHOWN),
    deliveries: channel.recentDeliveries.slice(0, CHANNEL_DELIVERIES_SHOWN),
  };
}
