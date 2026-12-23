import Foundation
import Testing
@testable import RightKitLicense

#if canImport(Combine)
@MainActor
@Test func guardMessagesRefuseBeforeAnyRequest() async {
    var messages = LicenseMessages()
    messages.emptyKey = "paste a key"
    messages.noActivationToken = "no token"
    messages.linkNeedsLicense = "activate first"
    let client = LicenseActivationClient(
        configuration: LicenseClientConfiguration(
            app: "test", baseURL: URL(string: "https://licenses.invalid")!, appVersion: "1",
            deviceID: { "device" }, session: .shared, publicKeyBase64url: nil),
        store: InMemoryLicenseStore())
    let controller = LicenseController(client: client, messages: messages)
    await controller.activate("  \n")
    #expect(controller.message == "paste a key")
    await controller.activateLease("")
    #expect(controller.message == "paste a key")
    await controller.refresh(silent: true)
    #expect(controller.message == "paste a key")
    await controller.refresh()
    #expect(controller.message == "no token")
    #expect(await controller.requestWindowsLinkCode() == nil)
    #expect(controller.message == "activate first")
}
#endif
