#if canImport(UIKit) && !os(watchOS)
import SwiftUI
import UIKit

/// A leading screen-edge swipe that works over scroll views and stays off while a sheet is presented.
public struct NavigationEdgeGesture: UIViewRepresentable {
    private let enabled: Bool
    private let navigate: () -> Void

    public init(enabled: Bool, navigate: @escaping () -> Void) {
        self.enabled = enabled
        self.navigate = navigate
    }

    public func makeUIView(context: Context) -> EdgeObserverView { EdgeObserverView() }

    public func updateUIView(_ view: EdgeObserverView, context: Context) {
        view.navigate = navigate
        view.edgePan.isEnabled = enabled
    }

    public static func dismantleUIView(_ view: EdgeObserverView, coordinator: ()) {
        view.detach()
    }

    public final class EdgeObserverView: UIView, UIGestureRecognizerDelegate {
        var navigate: () -> Void = {}
        private weak var observedWindow: UIWindow?
        lazy var edgePan: UIScreenEdgePanGestureRecognizer = {
            let recognizer = UIScreenEdgePanGestureRecognizer(target: self, action: #selector(handle(_:)))
            recognizer.edges = .left
            recognizer.cancelsTouchesInView = true
            recognizer.delegate = self
            return recognizer
        }()

        public override func didMoveToWindow() {
            super.didMoveToWindow()
            guard observedWindow !== window else { return }
            detach()
            observedWindow = window
            window?.addGestureRecognizer(edgePan)
        }

        func detach() {
            observedWindow?.removeGestureRecognizer(edgePan)
            observedWindow = nil
        }

        public override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            observedWindow?.rootViewController?.presentedViewController == nil
        }

        public func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                               shouldBeRequiredToFailBy otherGestureRecognizer: UIGestureRecognizer) -> Bool {
            otherGestureRecognizer is UIPanGestureRecognizer
        }

        @objc private func handle(_ recognizer: UIScreenEdgePanGestureRecognizer) {
            guard recognizer.state == .ended else { return }
            let offset = recognizer.translation(in: observedWindow)
            guard offset.x > 60, offset.x > abs(offset.y) * 1.8 else { return }
            navigate()
        }
    }
}
#endif
