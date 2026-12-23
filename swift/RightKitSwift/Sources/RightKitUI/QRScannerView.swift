#if os(iOS)
import AVFoundation
import SwiftUI
import UIKit

/// A full-bleed camera view that reports the first QR code it accepts: a URL, or any text.
public struct QRScannerView: UIViewControllerRepresentable {
    private let queueLabel: String
    private let backgroundColor: UIColor
    private let accept: (String) -> Bool

    public init(queueLabel: String, backgroundColor: UIColor, onScan: @escaping (URL) -> Void) {
        self.queueLabel = queueLabel
        self.backgroundColor = backgroundColor
        accept = { text in
            guard let url = URL(string: text) else { return false }
            onScan(url)
            return true
        }
    }

    private init(queueLabel: String, backgroundColor: UIColor, accept: @escaping (String) -> Bool) {
        self.queueLabel = queueLabel
        self.backgroundColor = backgroundColor
        self.accept = accept
    }

    /// A view that reports the first QR code whatever its text. A factory, so that a trailing closure on
    /// the initialiser stays the URL one.
    public static func anyText(
        queueLabel: String, backgroundColor: UIColor, onText: @escaping (String) -> Void
    ) -> QRScannerView {
        QRScannerView(queueLabel: queueLabel, backgroundColor: backgroundColor, accept: { text in
            onText(text)
            return true
        })
    }

    public func makeUIViewController(context: Context) -> QRScannerViewController {
        let controller = QRScannerViewController(queueLabel: queueLabel, backgroundColor: backgroundColor)
        controller.accept = accept
        return controller
    }

    public func updateUIViewController(_ uiViewController: QRScannerViewController, context: Context) {}
}

actor QRCaptureSession {
    private let queue: DispatchSerialQueue
    private let session = AVCaptureSession()

    init(queueLabel: String) {
        queue = DispatchSerialQueue(label: queueLabel)
    }

    nonisolated var unownedExecutor: UnownedSerialExecutor {
        queue.asUnownedSerialExecutor()
    }

    func configure(delegate: QRScannerViewController) -> Bool {
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else { return false }
        session.addInput(input)

        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return false }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(delegate, queue: .main)
        output.metadataObjectTypes = [.qr]
        return true
    }

    func makePreviewLayer() -> sending AVCaptureVideoPreviewLayer {
        nonisolated(unsafe) let layer = AVCaptureVideoPreviewLayer(session: session)
        return layer
    }

    func start() {
        if !session.isRunning { session.startRunning() }
    }

    func stop() {
        if session.isRunning { session.stopRunning() }
    }
}

public final class QRScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var accept: ((String) -> Bool)?

    private let captureSession: QRCaptureSession
    private let background: UIColor
    private var sessionTask: Task<Void, Never>?
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var hasScanned = false

    init(queueLabel: String, backgroundColor: UIColor) {
        captureSession = QRCaptureSession(queueLabel: queueLabel)
        background = backgroundColor
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) is not supported")
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = background
        enqueue { [self] in
            guard await captureSession.configure(delegate: self) else { return }
            let layer = await captureSession.makePreviewLayer()
            layer.videoGravity = .resizeAspectFill
            layer.frame = view.bounds
            view.layer.addSublayer(layer)
            previewLayer = layer
        }
    }

    public override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    public override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        enqueue { [captureSession] in await captureSession.start() }
    }

    public override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        enqueue { [captureSession] in await captureSession.stop() }
    }

    private func enqueue(_ operation: @escaping @MainActor () async -> Void) {
        let previous = sessionTask
        sessionTask = Task {
            await previous?.value
            await operation()
        }
    }

    public nonisolated func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        guard let object = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
              object.type == .qr,
              let text = object.stringValue else { return }
        Task { @MainActor [weak self] in
            self?.handleScan(text)
        }
    }

    @MainActor
    private func handleScan(_ text: String) {
        guard !hasScanned else { return }
        hasScanned = true
        if accept?(text) != true { hasScanned = false }
    }
}
#endif
