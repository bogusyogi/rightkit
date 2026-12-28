#if os(iOS)
import AVFoundation
import SwiftUI
import UIKit

struct RemoteDesktopSurface: UIViewRepresentable {
    let session: RemoteDesktopSession
    let mode: RemoteDesktopPointerMode
    let controlling: Bool
    @Binding var keyboardShown: Bool

    func makeUIView(context: Context) -> RemoteDesktopSurfaceView {
        let view = RemoteDesktopSurfaceView(session: session)
        view.keyboardClosed = { keyboardShown = false }
        session.sink = view
        return view
    }

    func updateUIView(_ view: RemoteDesktopSurfaceView, context: Context) {
        view.keyboardClosed = { keyboardShown = false }
        view.refresh(mode: mode, controlling: controlling)
        view.setKeyboard(shown: keyboardShown && controlling)
    }
}

private final class DisplayLayerView: UIView {
    override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
    var display: AVSampleBufferDisplayLayer? { layer as? AVSampleBufferDisplayLayer }
}

private final class KeyboardInputView: UIView, UIKeyInput {
    var onText: (String) -> Void = { _ in }
    var onDelete: () -> Void = {}
    var onResign: () -> Void = {}
    var autocorrectionType: UITextAutocorrectionType = .no
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var keyboardType: UIKeyboardType = .asciiCapable

    override var canBecomeFirstResponder: Bool { true }
    var hasText: Bool { true }
    func insertText(_ text: String) { onText(text) }
    func deleteBackward() { onDelete() }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { onResign() }
        return resigned
    }
}

/// The picture and its touch handling. Two fingers either zoom or scroll, whichever they start doing.
final class RemoteDesktopSurfaceView: UIView, RemoteDesktopVideoSink, UIGestureRecognizerDelegate {
    private enum TwoFinger { case zoom, scroll }

    private let session: RemoteDesktopSession
    private let decoder = H264Decoder()
    private let video = DisplayLayerView()
    private let cursorDot = UIView()
    private let keyboard = KeyboardInputView()
    private var viewport = RemoteDesktopViewport()
    private var cursor = CGPoint(x: 0.5, y: 0.5)
    private var twoFinger: TwoFinger?
    private var mode = RemoteDesktopPointerMode.trackpad
    private var controlling = false
    private var lastLocation = CGPoint.zero
    var keyboardClosed: () -> Void = {}

    init(session: RemoteDesktopSession) {
        self.session = session
        super.init(frame: .zero)
        clipsToBounds = true
        backgroundColor = .black
        video.display?.videoGravity = .resizeAspect
        video.isUserInteractionEnabled = false
        addSubview(video)
        cursorDot.frame = CGRect(x: 0, y: 0, width: 14, height: 14)
        cursorDot.layer.cornerRadius = 7
        cursorDot.layer.borderWidth = 2
        cursorDot.layer.borderColor = UIColor.white.cgColor
        cursorDot.backgroundColor = UIColor.black.withAlphaComponent(0.4)
        cursorDot.isUserInteractionEnabled = false
        cursorDot.isHidden = true
        addSubview(cursorDot)
        keyboard.onText = { [weak session] in session?.type($0) }
        keyboard.onDelete = { [weak session] in session?.tap(.backspace) }
        keyboard.onResign = { [weak self] in self?.keyboardClosed() }
        addSubview(keyboard)
        addGestures()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    func show(_ accessUnit: Data) -> Bool {
        guard let display = video.display, let sample = decoder.decode(accessUnit) else { return false }
        let renderer = display.sampleBufferRenderer
        if renderer.status == .failed { renderer.flush() }
        renderer.enqueue(sample)
        if let size = decoder.dimensions, size != viewport.content {
            viewport.content = size
            viewport.clampOffset()
            place()
        }
        return true
    }

    func clear() {
        decoder.reset()
        video.display?.sampleBufferRenderer.flush(removingDisplayedImage: true, completionHandler: nil)
    }

    func refresh(mode: RemoteDesktopPointerMode, controlling: Bool) {
        self.mode = mode
        self.controlling = controlling
        place()
    }

    func setKeyboard(shown: Bool) {
        if shown, !keyboard.isFirstResponder {
            _ = keyboard.becomeFirstResponder()
        } else if !shown, keyboard.isFirstResponder {
            _ = keyboard.resignFirstResponder()
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        viewport.container = bounds.size
        viewport.clampOffset()
        place()
    }

    private func place() {
        let rect = viewport.pictureRect
        video.frame = rect.isEmpty ? bounds : rect
        cursorDot.isHidden = !(controlling && mode == .trackpad) || rect.isEmpty
        cursorDot.center = viewport.point(at: cursor)
    }

    private func addGestures() {
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(held))
        let drag = UILongPressGestureRecognizer(target: self, action: #selector(tapDragged))
        drag.numberOfTapsRequired = 1
        drag.minimumPressDuration = 0.1
        let move = UIPanGestureRecognizer(target: self, action: #selector(moved))
        move.maximumNumberOfTouches = 1
        let two = UIPanGestureRecognizer(target: self, action: #selector(twoFingersMoved))
        two.minimumNumberOfTouches = 2
        two.maximumNumberOfTouches = 2
        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(pinched))
        for gesture in [tap, hold, drag, move, two, pinch] {
            gesture.delegate = self
            addGestureRecognizer(gesture)
        }
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                           shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        let pair = [gestureRecognizer, other]
        return pair.contains { $0 is UIPinchGestureRecognizer }
            && pair.contains { ($0 as? UIPanGestureRecognizer)?.minimumNumberOfTouches == 2 }
    }

    private func movePointer(to normalized: CGPoint) {
        cursor = normalized
        session.send(.pointer(x: normalized.x, y: normalized.y))
        place()
    }

    private func moveCursor(by delta: CGPoint) {
        let rect = viewport.pictureRect
        guard rect.width > 0, rect.height > 0 else { return }
        movePointer(to: CGPoint(x: min(max(cursor.x + delta.x / rect.width, 0), 1),
                                y: min(max(cursor.y + delta.y / rect.height, 0), 1)))
        let at = viewport.point(at: cursor)
        let inside = CGPoint(x: min(max(at.x, 0), bounds.width), y: min(max(at.y, 0), bounds.height))
        viewport.pan(by: CGSize(width: inside.x - at.x, height: inside.y - at.y))
        place()
    }

    private func press(_ down: Bool) {
        session.send(.button(.left, down: down, x: cursor.x, y: cursor.y))
    }

    private func aim(at location: CGPoint) {
        guard mode == .direct, let target = viewport.normalized(location) else { return }
        movePointer(to: target)
    }

    @objc private func tapped(_ gesture: UITapGestureRecognizer) {
        guard controlling else { return }
        aim(at: gesture.location(in: self))
        session.click(.left, x: cursor.x, y: cursor.y)
    }

    @objc private func held(_ gesture: UILongPressGestureRecognizer) {
        guard controlling, gesture.state == .began else { return }
        aim(at: gesture.location(in: self))
        session.click(.right, x: cursor.x, y: cursor.y)
        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
    }

    @objc private func tapDragged(_ gesture: UILongPressGestureRecognizer) {
        guard controlling else { return }
        let location = gesture.location(in: self)
        switch gesture.state {
        case .began:
            aim(at: location)
            press(true)
        case .changed:
            if mode == .direct {
                aim(at: location)
            } else {
                moveCursor(by: CGPoint(x: location.x - lastLocation.x, y: location.y - lastLocation.y))
            }
        case .ended, .cancelled, .failed:
            press(false)
        default:
            break
        }
        lastLocation = location
    }

    @objc private func moved(_ gesture: UIPanGestureRecognizer) {
        let delta = gesture.translation(in: self)
        gesture.setTranslation(.zero, in: self)
        guard controlling else {
            viewport.pan(by: CGSize(width: delta.x, height: delta.y))
            return place()
        }
        if mode == .trackpad { return moveCursor(by: delta) }
        let location = gesture.location(in: self)
        switch gesture.state {
        case .began:
            aim(at: CGPoint(x: location.x - delta.x, y: location.y - delta.y))
            press(true)
            aim(at: location)
        case .changed:
            aim(at: location)
        case .ended, .cancelled, .failed:
            press(false)
        default:
            break
        }
    }

    @objc private func twoFingersMoved(_ gesture: UIPanGestureRecognizer) {
        if gesture.state == .ended || gesture.state == .cancelled { twoFinger = nil; return }
        let total = gesture.translation(in: self)
        if twoFinger == nil, controlling, hypot(total.x, total.y) > 12 { twoFinger = .scroll }
        if controlling, twoFinger == nil { return }
        gesture.setTranslation(.zero, in: self)
        if controlling, twoFinger == .scroll {
            session.send(.scroll(x: cursor.x, y: cursor.y, dx: total.x, dy: total.y))
        } else {
            viewport.pan(by: CGSize(width: total.x, height: total.y))
            place()
        }
    }

    @objc private func pinched(_ gesture: UIPinchGestureRecognizer) {
        if gesture.state == .ended || gesture.state == .cancelled { twoFinger = nil; return }
        if twoFinger == nil, abs(gesture.scale - 1) > 0.08 { twoFinger = .zoom }
        guard twoFinger == .zoom else { return }
        viewport.zoom(by: gesture.scale, around: gesture.location(in: self))
        gesture.scale = 1
        place()
    }
}
#endif
