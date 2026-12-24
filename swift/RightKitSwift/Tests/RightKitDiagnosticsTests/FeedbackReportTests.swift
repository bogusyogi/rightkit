import Foundation
import Testing
@testable import RightKitDiagnostics

@Test func aReportNamesItsSenderFromTheDiagnosticsBlock() async throws {
    let diagnostics = FeedbackDiagnosticsBlock(
        installId: "install", appVersion: "1.2", osVersion: "26", deviceModel: "phone",
        connectionCheckSummary: [])
    let url = try #require(URL(string: "https://example.invalid/feedback"))
    let outcome = try await FeedbackClient(endpoint: url, platform: "ios").submit(
        channel: "Suggestion", message: "hello", diagnostics: diagnostics,
        send: { request in
            let body = try #require(request.httpBody)
            let fields = try #require(JSONSerialization.jsonObject(with: body) as? [String: Any])
            #expect(fields["install_id"] as? String == "install")
            #expect(fields["app_version"] as? String == "1.2")
            #expect(fields["channel"] as? String == "Suggestion")
            #expect(fields["message"] as? String == "hello")
            #expect(fields["diagnostics"] as? String == diagnostics.renderedText)
            let response = try #require(HTTPURLResponse(url: url, statusCode: 202, httpVersion: nil, headerFields: nil))
            return (Data(#"{"report_id":"r1"}"#.utf8), response)
        })
    #expect(outcome == .sent(reportId: "r1"))
}

@MainActor
@Test func aDraftNoMailAppTakesReportsMailUnavailable() async {
    let model = FeedbackSubmissionModel(messages: .init(rateLimited: "", unreachable: ""))
    model.openMail(
        to: "help@example.invalid", subject: "s", message: "m", diagnostics: "d",
        open: { _, done in done(false) }, onOpened: { Issue.record("a refused draft counted as opened") })
    for _ in 0 ..< 1_000 where !model.mailUnavailable { await Task.yield() }
    #expect(model.mailUnavailable)
}

@MainActor
@Test func aDraftAMailAppTakesCarriesTheReportAndFinishes() async {
    let model = FeedbackSubmissionModel(messages: .init(rateLimited: "", unreachable: ""))
    var opened: URL?
    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
        model.openMail(
            to: "help@example.invalid", subject: "s", message: "m", diagnostics: "d",
            open: { url, done in
                opened = url
                done(true)
            },
            onOpened: { continuation.resume() })
    }
    #expect(opened == FeedbackMail.url(
        to: "help@example.invalid", subject: "s", body: FeedbackMail.body(message: "m", diagnostics: "d")))
    #expect(!model.mailUnavailable)
}
