#if os(iOS)
import SwiftTerm
import SwiftUI
import UIKit

/// Reaches the live SwiftTerm view for the key bar.
@MainActor
final class RemoteTerminalViewBox {
    weak var view: TerminalView?

    var applicationCursor: Bool { view?.getTerminal().applicationCursor ?? false }

    func toggleKeyboard() {
        guard let view else { return }
        if view.isFirstResponder { _ = view.resignFirstResponder() } else { _ = view.becomeFirstResponder() }
    }
}

/// SwiftTerm's view: scrollback, selection and copy, IME input and cell sizing.
struct RemoteTerminalSurface: UIViewRepresentable {
    let model: RemoteTerminalModel
    let box: RemoteTerminalViewBox

    func makeCoordinator() -> Coordinator { Coordinator(model: model) }

    func makeUIView(context: Context) -> TerminalView {
        let view = TerminalView(frame: .zero)
        view.terminalDelegate = context.coordinator
        view.inputAccessoryView = nil
        view.getTerminal().changeHistorySize(10_000)
        view.accessibilityIdentifier = "terminal.surface"
        box.view = view
        model.attach { [weak view] data in view?.feed(byteArray: [UInt8](data)[...]) }
        DispatchQueue.main.async { [weak view] in _ = view?.becomeFirstResponder() }
        return view
    }

    func updateUIView(_ view: TerminalView, context: Context) {}

    @MainActor
    final class Coordinator: NSObject, @preconcurrency TerminalViewDelegate {
        private let model: RemoteTerminalModel

        init(model: RemoteTerminalModel) { self.model = model }

        func send(source: TerminalView, data: ArraySlice<UInt8>) { model.type(Data(data)) }
        func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) { model.resize(cols: newCols, rows: newRows) }
        func clipboardCopy(source: TerminalView, content: Data) {}
        func setTerminalTitle(source: TerminalView, title: String) {}
        func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
        func scrolled(source: TerminalView, position: Double) {}
        func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {}
        func bell(source: TerminalView) {}
        func iTermContent(source: TerminalView, content: ArraySlice<UInt8>) {}
        func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
    }
}
#endif
