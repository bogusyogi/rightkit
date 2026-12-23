#if os(iOS)
import Foundation
import Testing
@testable import RightKitImportQueue

@MainActor
@Test func shareFailuresKeepTheirCodesAndWording() {
    let runner = ShareIntakeRunner(
        configuration: ShareIntakeConfiguration(groupID: "group.test"), errorDomain: "Share",
        rejectedMessage: "rejected", queueFailedMessage: "queue")
    #expect(runner.rejection().code == 2)
    #expect(runner.rejection().localizedDescription == "rejected")
    let failed = runner.queueFailure(CancellationError())
    #expect(failed.code == 1 && failed.domain == "Share")
    #expect(failed.userInfo[NSUnderlyingErrorKey] is CancellationError)
}
#endif
