#if os(iOS)
@preconcurrency import GameController
import SwiftUI
import UIKit

public enum HardwarePushToTalkKey: String, CaseIterable, Identifiable, Sendable {
    case control = "ctrl"
    case leftOption = "lalt"
    case rightOption = "ralt"

    public var id: String { rawValue }
}

/// `UserDefaults` keys the host persists its hardware-control settings under.
public struct HardwareRecordingControlKeys: Sendable {
    public var pushToTalkEnabled: String
    public var pushToTalkKey: String
    public var middleButtonEnabled: String

    public init(pushToTalkEnabled: String, pushToTalkKey: String, middleButtonEnabled: String) {
        self.pushToTalkEnabled = pushToTalkEnabled
        self.pushToTalkKey = pushToTalkKey
        self.middleButtonEnabled = middleButtonEnabled
    }
}

/// iPad hardware keyboard push-to-talk & middle-button toggle while the app is foreground.
@MainActor
public final class HardwareRecordingControls: ObservableObject {
    @Published public var pushToTalkEnabled: Bool {
        didSet {
            UserDefaults.standard.set(pushToTalkEnabled, forKey: keys.pushToTalkEnabled)
            hold.isEnabled = pushToTalkEnabled
            hold.invalidateInputState(cancelOwned: !pushToTalkEnabled)
        }
    }
    @Published public var pushToTalkKey: HardwarePushToTalkKey {
        didSet {
            UserDefaults.standard.set(pushToTalkKey.rawValue, forKey: keys.pushToTalkKey)
            hold.invalidateInputState(cancelOwned: true)
        }
    }
    @Published public var middleMouseEnabled: Bool {
        didSet { UserDefaults.standard.set(middleMouseEnabled, forKey: keys.middleButtonEnabled) }
    }

    private let keys: HardwareRecordingControlKeys
    private let onMiddleToggle: @MainActor () -> Void
    private let hold = PushToTalkHoldController()
    private weak var pointerWindow: UIWindow?
    private var pointerLocation: CGPoint?
    private var keyboard: GCKeyboard?
    private var mouse: GCMouse?
    private var observers: [NSObjectProtocol] = []
    private var installed = false

    public init(keys: HardwareRecordingControlKeys, onMiddleToggle: @escaping @MainActor () -> Void = {}) {
        self.keys = keys
        self.onMiddleToggle = onMiddleToggle
        let defaults = UserDefaults.standard
        pushToTalkEnabled = defaults.object(forKey: keys.pushToTalkEnabled) as? Bool ?? true
        pushToTalkKey = HardwarePushToTalkKey(rawValue: defaults.string(forKey: keys.pushToTalkKey) ?? "ctrl") ?? .control
        middleMouseEnabled = defaults.object(forKey: keys.middleButtonEnabled) as? Bool ?? true
        hold.isEnabled = pushToTalkEnabled
    }

    public func install(host: any HardwareRecordingHost) {
        guard UIDevice.current.userInterfaceIdiom == .pad else { return }
        hold.host = host
        guard !installed else { return }
        installed = true

        #if canImport(GameController)
        attachKeyboard()
        attachMouse()
        observers.append(NotificationCenter.default.addObserver(
            forName: .GCKeyboardDidDisconnect,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in self?.resetForInputDisconnect() }
        })
        observers.append(NotificationCenter.default.addObserver(
            forName: .GCKeyboardDidConnect,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in self?.attachKeyboard() }
        })
        observers.append(NotificationCenter.default.addObserver(
            forName: .GCMouseDidDisconnect,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in self?.resetMouse() }
        })
        observers.append(NotificationCenter.default.addObserver(
            forName: .GCMouseDidConnect,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in self?.attachMouse() }
        })
        #endif
    }

    public func updateScenePhase(_ phase: ScenePhase) {
        guard phase == .active else {
            hold.isSceneActive = false
            hold.cancelOwnedSession()
            return
        }
        hold.isSceneActive = true
        if installed {
            attachKeyboard()
            attachMouse()
        }
    }

    public func updatePointer(point: CGPoint, in window: UIWindow?) {
        pointerLocation = point
        pointerWindow = window
    }

    public func uninstall() {
        hold.isSceneActive = false
        hold.cancelOwnedSession()
        hold.stopArming()
        keyboard?.keyboardInput?.keyChangedHandler = nil
        mouse?.mouseInput?.middleButton?.pressedChangedHandler = nil
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        installed = false
    }

    private func attachKeyboard() {
        guard let keyboard = GCKeyboard.coalesced else { return }
        self.keyboard = keyboard
        keyboard.keyboardInput?.keyChangedHandler = { @Sendable [weak self] _, _, keyCode, pressed in
            Task { @MainActor [weak self] in self?.keyboardChanged(keyCode: keyCode, pressed: pressed) }
        }
    }

    private func attachMouse() {
        guard let mouse = GCMouse.current ?? GCMouse.mice().first,
              let middle = mouse.mouseInput?.middleButton else { return }
        self.mouse = mouse
        middle.pressedChangedHandler = { @Sendable [weak self] (_: GCControllerButtonInput, _: Float, pressed: Bool) in
            guard pressed else { return }
            Task { @MainActor [weak self] in self?.middleButtonPressed() }
        }
    }

    private func keyboardChanged(keyCode: GCKeyCode, pressed: Bool) {
        guard UIDevice.current.userInterfaceIdiom == .pad else { return }

        if isSelectedKey(keyCode) {
            hold.selectedKeyChanged(Int(keyCode.rawValue), pressed: pressed) { isHubInputAvailable }
            return
        }
        guard pressed else { return }
        hold.otherKeyPressed { isHubInputAvailable }
    }

    private func isSelectedKey(_ code: GCKeyCode) -> Bool {
        switch pushToTalkKey {
        case .control: return code == GCKeyCode.leftControl || code == GCKeyCode.rightControl
        case .leftOption: return code == GCKeyCode.leftAlt
        case .rightOption: return code == GCKeyCode.rightAlt
        }
    }

    private func resetForInputDisconnect() {
        hold.cancelOwnedSession()
        keyboard?.keyboardInput?.keyChangedHandler = nil
        keyboard = nil
    }

    private func resetMouse() {
        mouse?.mouseInput?.middleButton?.pressedChangedHandler = nil
        mouse = nil
    }

    private func middleButtonPressed() {
        guard hold.isSceneActive, middleMouseEnabled, hold.host != nil, isHubInputAvailable,
              isSafeMiddleTarget else { return }
        guard !hold.ownsSession else { return }
        let inputGeneration = hold.generation
        Task { @MainActor [weak self] in
            guard let self, self.hold.isSceneActive, self.hold.generation == inputGeneration,
                  let host = self.hold.host, !host.isCaptureTranscribing else { return }
            self.onMiddleToggle()
            await host.toggleCapture()
        }
    }

    private var isSafeMiddleTarget: Bool {
        guard let window = pointerWindow,
              window.windowScene?.activationState == .foregroundActive,
              let point = pointerLocation,
              let target = window.hitTest(point, with: nil) else { return false }
        var view: UIView? = target
        while let current = view {
            if current is UIControl || current is UITextField || current is UITextView { return false }
            let traits = current.accessibilityTraits
            let interactive: UIAccessibilityTraits = [.button, .link, .adjustable, .keyboardKey, .searchField, .tabBar]
            if !traits.intersection(interactive).isEmpty || current.gestureRecognizers?.isEmpty == false { return false }
            view = current.superview
        }
        return true
    }

    private var activeWindow: UIWindow? {
        if let pointerWindow, pointerWindow.windowScene?.activationState == .foregroundActive {
            return pointerWindow
        }
        return UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .filter { $0.activationState == .foregroundActive }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)
    }

    private var isHubInputAvailable: Bool {
        guard let window = activeWindow,
              window.rootViewController?.presentedViewController == nil else { return false }
        return firstResponder(in: window) == nil
    }

    private func firstResponder(in view: UIView) -> UIView? {
        if view.isFirstResponder { return view }
        for child in view.subviews {
            if let responder = firstResponder(in: child) { return responder }
        }
        return nil
    }
}

/// Invisible view reporting the pointer position, so a middle click over a control is ignored.
public struct HardwarePointerProbe: UIViewRepresentable {
    private let onLocation: (CGPoint, UIWindow?) -> Void

    public init(onLocation: @escaping (CGPoint, UIWindow?) -> Void) { self.onLocation = onLocation }

    public func makeCoordinator() -> Coordinator { Coordinator(onLocation: onLocation) }

    public func makeUIView(context: Context) -> UIView {
        let view = PointerProbeView()
        view.coordinator = context.coordinator
        return view
    }

    public func updateUIView(_ view: UIView, context: Context) {
        (view as? PointerProbeView)?.coordinator = context.coordinator
    }

    public final class Coordinator: NSObject, UIPointerInteractionDelegate {
        let onLocation: (CGPoint, UIWindow?) -> Void
        init(onLocation: @escaping (CGPoint, UIWindow?) -> Void) { self.onLocation = onLocation }
        func report(_ point: CGPoint, in window: UIWindow?) { onLocation(point, window) }
        public func pointerInteraction(_ interaction: UIPointerInteraction, regionFor request: UIPointerRegionRequest, defaultRegion: UIPointerRegion) -> UIPointerRegion? {
            let view = interaction.view
            let point = view?.convert(request.location, to: view?.window)
            onLocation(point ?? request.location, view?.window)
            return defaultRegion
        }
    }
}

private final class PointerProbeView: UIView {
    weak var coordinator: HardwarePointerProbe.Coordinator? {
        didSet { installInteractionsIfNeeded() }
    }
    private var installedInteractions = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .clear
        isUserInteractionEnabled = true
        addGestureRecognizer(UIHoverGestureRecognizer(target: self, action: #selector(pointerMoved(_:))))
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        event?.type == .hover ? self : nil
    }

    @objc private func pointerMoved(_ recognizer: UIHoverGestureRecognizer) {
        guard let coordinator, recognizer.state == .began || recognizer.state == .changed else { return }
        let point = recognizer.location(in: self)
        coordinator.report(convert(point, to: window), in: window)
    }

    private func installInteractionsIfNeeded() {
        guard !installedInteractions, coordinator != nil, #available(iOS 13.4, *) else { return }
        installedInteractions = true
        addInteraction(UIPointerInteraction(delegate: coordinator))
    }
}
#endif
