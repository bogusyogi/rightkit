import Foundation

extension CallbackURLController {
    /// Takes the waiting request at once, runs it, then opens the caller's success or error address.
    public func handle(
        _ request: CallbackURLRequest,
        perform: @escaping @MainActor (CallbackURLRequest) async -> Result<Void, CallbackURLFailure>,
        open: @escaping @MainActor (URL) async -> Void
    ) {
        consume()
        Task {
            await begin(request, perform: perform)
            if let url = redirectURL { await open(url) }
        }
    }
}
