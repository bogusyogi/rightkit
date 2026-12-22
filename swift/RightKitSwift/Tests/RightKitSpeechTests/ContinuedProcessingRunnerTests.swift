#if os(macOS)
import XCTest
@testable import RightKitSpeech

final class ContinuedProcessingRunnerTests: XCTestCase {
    @MainActor
    func testHostsWithoutContinuedProcessingRunTheWorkThemselves() async {
        let runner = ContinuedProcessingRunner<Int>(
            configuration: ContinuedProcessingConfiguration(
                permittedIdentifier: "p.*", identifier: "p.main", title: "t", subtitle: "s"
            ),
            isAppActive: { true },
            succeeded: { _ in true },
            trace: { _, _ in }
        )
        let result = await runner.performIfEligible { 1 }
        guard case .unavailable = result else { return XCTFail("expected unavailable") }
    }
}
#endif
