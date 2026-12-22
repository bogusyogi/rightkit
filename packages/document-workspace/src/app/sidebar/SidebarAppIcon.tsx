import { workspaceConfig } from "../../config.js";

/** The host app's own icon. Decorative: the name beside it, or the window title, says which app it is. */
export function SidebarAppIcon() {
  const src = workspaceConfig().appIconUrl;
  if (!src) return null;
  return <img className="vr-app-icon" src={src} alt="" width={28} height={28} draggable={false} />;
}
