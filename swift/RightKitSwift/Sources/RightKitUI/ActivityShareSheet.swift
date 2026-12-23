#if os(iOS)
import SwiftUI
import UIKit

/// The system share sheet, given the popover anchor iPad requires.
public struct ActivityShareSheet: UIViewControllerRepresentable {
    private let items: [Any]

    public init(items: [Any]) {
        self.items = items
    }

    public func makeUIViewController(context: Context) -> UIActivityViewController {
        let controller = UIActivityViewController(activityItems: items, applicationActivities: nil)
        if let popover = controller.popoverPresentationController {
            popover.sourceView = UIView(frame: .zero)
            popover.sourceRect = CGRect(x: 0, y: 0, width: 1, height: 1)
        }
        return controller
    }

    public func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
#endif
