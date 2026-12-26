#if !os(watchOS)
import Foundation
import RightKitJobQueue
import RightKitStore
extension SessionViewModel {
    public func send(text: String) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !busy else { return }
        busy = true
        syncTranscript()
        defer {
            busy = false
            syncTranscript()
        }
        let nonce = UUID().uuidString
        pendingNonces.insert(nonce)
        msgs.append(TranscriptMessage(
            id: "u\(Int(Date().timeIntervalSince1970 * 1000))", role: .user, text: trimmed, nonce: nonce
        ))
        let message = OutboxMessage(nonce: nonce, text: trimmed)
        guard connectionState.isOnline, outbox.isEmpty else {
            await enqueueOutbox(message)
            return
        }
        do {
            try await deliver(message)
        } catch DaemonError.transport {
            await enqueueOutbox(message)
        } catch {
            pendingNonces.remove(nonce)
            reportFailure(labels.sendFailed, error)
        }
    }

    func deliver(_ message: OutboxMessage) async throws {
        let receipt = try await client.sendMessage(
            session: sessionId, text: message.text, nonce: message.nonce, workspaceRoot: nil
        )
        guard let receipt else { return }
        recordDelivery(receipt, nonce: message.nonce)
        if receipt.state.isNotDelivered {
            pendingNonces.remove(message.nonce)
            reportDeliveryRefused(receipt.state)
        }
    }

    func enqueueOutbox(_ message: OutboxMessage) async {
        guard let outboxQueue else {
            pendingNonces.remove(message.nonce)
            reportFailure(labels.sendFailed, DaemonError.transport(labels.outboxUnavailable))
            return
        }
        do {
            try await outboxQueue.enqueue(message)
        } catch {
            pendingNonces.remove(message.nonce)
            reportFailure(labels.sendFailed, DaemonError.transport(labels.outboxNotSaved))
            return
        }
        await refreshOutbox()
    }

    func refreshOutbox() async {
        guard let outboxQueue else { return }
        outbox = MessageOutbox.entries(await outboxQueue.all, removing: outboxRemoved)
    }

    public func setOutboxPaused(_ paused: Bool) {
        outboxPaused = paused
        saveOutboxControls()
        if !paused { Task { [weak self] in await self?.drainOutbox() } }
    }

    @discardableResult
    public func removeOutboxEntry(id: String) -> String? {
        guard let entry = outbox.first(where: { $0.id == id }), !entry.inFlight else { return nil }
        outboxRemoved.insert(entry.nonce)
        saveOutboxControls()
        outbox.removeAll { $0.id == id }
        pendingNonces.remove(entry.nonce)
        msgs.removeAll { $0.nonce == entry.nonce }
        return entry.text
    }

    private func saveOutboxControls() {
        MessageOutbox.save(OutboxControls(paused: outboxPaused, removed: outboxRemoved), for: draftScope)
    }

    func drainOutbox() async {
        await refreshOutbox()
        guard let outboxQueue, !outboxDraining else { return }
        outboxDraining = true
        defer { outboxDraining = false }
        while !outboxPaused, connectionState.isOnline {
            guard let job = try? await outboxQueue.claim(leaseSeconds: MessageOutbox.claimLeaseSeconds) else { break }
            await refreshOutbox()
            if outboxRemoved.contains(job.payload.nonce) {
                try? await outboxQueue.fail(job.id, reason: "removed", retry: false)
                continue
            }
            do {
                try await deliver(job.payload)
                try? await outboxQueue.complete(job.id)
            } catch DaemonError.transport {
                try? await outboxQueue.fail(job.id, reason: "unreachable", retry: true)
                break
            } catch {
                pendingNonces.remove(job.payload.nonce)
                try? await outboxQueue.fail(job.id, reason: failureDetail(error), retry: false)
                reportFailure(labels.sendFailed, error)
            }
        }
        try? await outboxQueue.purgeFinished()
        let stored = Set(await outboxQueue.all.map { $0.payload.nonce })
        outboxRemoved.formIntersection(stored)
        saveOutboxControls()
        await refreshOutbox()
    }

    public func resolveToolApproval(
        toolCallId: String, approved: Bool, execpolicyAmendment: [String]? = nil
    ) async {
        guard submitInteraction(
            id: toolCallId,
            kind: .toolApproval,
            action: approved ? .approve : .decline
        ) else { return }
        do {
            try await client.resolveToolApproval(
                session: sessionId, toolCallId: toolCallId, approved: approved,
                execpolicyAmendment: execpolicyAmendment
            )
            resolveInteraction(id: toolCallId, kind: .toolApproval, approved: approved)
        } catch {
            failInteraction(id: toolCallId, kind: .toolApproval, message: failureDetail(error))
            reportFailure(approved ? labels.approveToolFailed : labels.skipToolFailed, error)
        }
    }

    public func answerQuestion(questionId: String, answers: [String]) async {
        guard submitInteraction(
            id: questionId,
            kind: .question,
            action: .answer(answers.joined(separator: "\n"))
        ) else { return }
        do {
            try await client.answerQuestion(session: sessionId, questionId: questionId, answers: answers)
            resolveInteraction(id: questionId, kind: .question, approved: true)
        } catch {
            failInteraction(id: questionId, kind: .question, message: failureDetail(error))
            reportFailure(labels.answerFailed, error)
        }
    }

    public func resolvePlan(planId: String, approved: Bool) async {
        guard submitInteraction(id: planId, kind: .plan, action: approved ? .approve : .decline) else { return }
        do {
            try await client.resolvePlan(session: sessionId, planId: planId, approved: approved)
            resolveInteraction(id: planId, kind: .plan, approved: approved)
        } catch {
            failInteraction(id: planId, kind: .plan, message: failureDetail(error))
            reportFailure(approved ? labels.approvePlanFailed : labels.rejectPlanFailed, error)
        }
    }

    public func interrupt() async {
        await run(labels.interruptFailed) { try await $0.interrupt(session: self.sessionId) }
    }

    public func steer(text: String) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        await run(labels.steerFailed) {
            try await $0.steer(session: self.sessionId, text: trimmed)
        }
    }

    public func setModel(_ newModel: String) async {
        let previous = model
        model = newModel
        do {
            try await client.setModel(session: sessionId, model: newModel)
        } catch {
            model = previous
            reportFailure(labels.setModelFailed, error)
        }
    }

    func run(_ failureTitle: String, _ action: @MainActor (any DaemonClienting) async throws -> Void) async {
        do {
            try await action(client)
        } catch {
            reportFailure(failureTitle, error)
        }
    }

    func reportFailure(_ title: String, _ error: Error) {
        let detail = failureDetail(error)
        msgs.append(TranscriptMessage(
            id: "le\(Int(Date().timeIntervalSince1970 * 1000))",
            role: .error,
            text: labels.failure(title, detail)
        ))
    }

    func recordDelivery(_ receipt: MessageDeliveryReceipt, nonce: String) {
        guard let index = msgs.lastIndex(where: { $0.nonce == nonce }) else { return }
        msgs[index].delivery = receipt
    }

    func reportDeliveryRefused(_ state: MessageDeliveryReceipt.State) {
        let reason = state == .unsupported ? labels.refusedUnsupported : labels.refused
        msgs.append(TranscriptMessage(
            id: "le\(Int(Date().timeIntervalSince1970 * 1000))", role: .error,
            text: labels.notDelivered(labels.sendFailed, reason)
        ))
    }

    func failureDetail(_ error: Error) -> String {
        switch error {
        case DaemonError.http(let status, _): return labels.httpStatus(status)
        case DaemonError.transport(let message): return message
        case DaemonError.decoding: return labels.unexpectedResponse
        default: return labels.connectionFailed
        }
    }
}
#endif
