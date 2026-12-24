import Foundation
import Testing
@testable import RightKitIntents

private let request = CallbackURLRequest(
    action: .newSession, parameters: [:], successURL: URL(string: "host://done"),
    errorURL: URL(string: "host://failed"), sourceName: nil)

@MainActor
@Test func aHandledRequestIsTakenAtOnceAndOpensItsSuccessAddress() async {
    let controller = CallbackURLController()
    controller.receive(request)
    let opened = await withCheckedContinuation { (continuation: CheckedContinuation<URL, Never>) in
        controller.handle(request, perform: { _ in .success(()) }, open: { continuation.resume(returning: $0) })
        #expect(controller.incoming == nil)
    }
    #expect(opened == request.successURL)
}

@MainActor
@Test func aFailedRequestOpensItsErrorAddress() async {
    let controller = CallbackURLController()
    let opened = await withCheckedContinuation { (continuation: CheckedContinuation<URL, Never>) in
        controller.handle(
            request, perform: { _ in .failure(.init("no")) }, open: { continuation.resume(returning: $0) })
    }
    #expect(opened == request.errorURL)
}
