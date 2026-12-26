#if !os(watchOS)
// Which part of an agent app an opened URL belongs to, in the order they are asked.
#if os(iOS) || os(macOS)
import Foundation
import RightKitAgentClient
import RightKitFS
import RightKitIntents

public enum AppLinkDispatch {
    /// The computer the link names is made current first. Then a callback request, a workspace route,
    /// an editor link (opened only inside a workspace), and anything else goes to the router.
    @MainActor
    public static func open(
        _ url: URL,
        scheme: String,
        routes: WorkspaceDeepLinkRouteParser,
        payload: PushWakePayload,
        daemons: DaemonStore,
        workspaces: LocalWorkspaceStore,
        router: PendingDeepLinkRouter<WorkspaceDeepLinkRoute>,
        callbacks: CallbackURLController,
        outsideWorkspacesMessage: String,
        edit: (URL) -> Void
    ) {
        daemons.activate(linkPeerID: payload.computerID(in: url))
        if let request = CallbackURLHandler.parse(url, redirectSchemes: [scheme]) {
            callbacks.receive(request)
            return
        }
        guard routes.parse(url) == nil else {
            _ = router.handle(url)
            return
        }
        switch EditorLink.opening(url, scheme: scheme, workspaces: workspaces.editorLinkWorkspaces) {
        case .notEditorLink: _ = router.handle(url)
        case .outsideWorkspaces: router.reportError(outsideWorkspacesMessage)
        case .open(let fileURL): edit(fileURL)
        }
    }
}
#endif
#endif
