#if os(iOS)
import SwiftUI
import UIKit

/// The system share sheet, given the popover anchor iPad requires. `finished` hears whether the user
/// completed an action, so a host can keep an item whose share was cancelled.
public struct ActivityShareSheet: UIViewControllerRepresentable {
    private let items: [Any]
    private let finished: ((Bool) -> Void)?

    public init(items: [Any], finished: ((Bool) -> Void)? = nil) {
        self.items = items
        self.finished = finished
    }

    public func makeUIViewController(context: Context) -> UIActivityViewController {
        let controller = UIActivityViewController(activityItems: items, applicationActivities: nil)
        if let finished {
            controller.completionWithItemsHandler = { _, completed, _, _ in finished(completed) }
        }
        if let popover = controller.popoverPresentationController {
            popover.sourceView = UIView(frame: .zero)
            popover.sourceRect = CGRect(x: 0, y: 0, width: 1, height: 1)
        }
        return controller
    }

    public func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
#endif
