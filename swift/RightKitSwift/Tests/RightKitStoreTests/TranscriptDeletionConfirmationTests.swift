import Foundation
import Testing
@testable import RightKitStore

@Test func aRemovalWaitsForItsConfirmation() {
    let request = TranscriptDeletionRequest.single(id: UUID())
    var confirmation = TranscriptDeletionConfirmation()
    var removed: [TranscriptDeletionRequest] = []

    confirmation.ask(request)
    #expect(confirmation.pending == request && confirmation.isPending)
    #expect(removed.isEmpty, "asking removes nothing")

    confirmation.cancel()
    #expect(!confirmation.isPending)
    #expect(removed.isEmpty)

    confirmation.ask(request)
    confirmation.confirm(request) { removed.append($0) }
    #expect(removed == [request])
    #expect(!confirmation.isPending)
}

@Test func aDialogThatDismissesItselfFirstStillRemovesWhatItShowed() {
    let request = TranscriptDeletionRequest.single(id: UUID())
    var confirmation = TranscriptDeletionConfirmation()
    var removed: [TranscriptDeletionRequest] = []
    confirmation.ask(request)
    confirmation.cancel()
    confirmation.confirm(request) { removed.append($0) }
    #expect(removed == [request])
}
