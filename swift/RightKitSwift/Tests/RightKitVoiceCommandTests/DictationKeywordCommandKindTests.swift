import XCTest
@testable import RightKitVoiceCommand

private enum Labels: DictationKeywordLabels {
    static func label(for command: DictationSpokenCommandKind) -> String {
        switch command {
        case .stop: return "WAKE_STOP"
        case .send: return "WAKE_SEND"
        case .cancel: return "WAKE_CANCEL"
        }
    }
}

final class DictationKeywordCommandKindTests: XCTestCase {
    func testEachLabelNamesItsCommandAndNoOtherTextDoes() {
        typealias Kind = DictationKeywordCommandKind<Labels>
        XCTAssertEqual(Kind.allCases.map(\.rawValue), ["WAKE_STOP", "WAKE_SEND", "WAKE_CANCEL"])
        XCTAssertEqual(Kind(rawValue: "WAKE_SEND")?.spokenKind, .send)
        XCTAssertNil(Kind(rawValue: "WAKE_OPEN"))
    }
}
