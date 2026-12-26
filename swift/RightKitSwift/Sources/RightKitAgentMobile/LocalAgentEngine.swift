#if !os(watchOS)
import Foundation

public struct LocalAgentEngine: Sendable {
    public typealias JSONCall = @convention(c) (UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    public typealias RuntimeFree = @convention(c) (OpaquePointer?) -> Void
    public typealias WasmExecute = @convention(c) (UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    public typealias WebRender = @convention(c) (UnsafePointer<CChar>?, Int) -> UnsafeMutablePointer<CChar>?
    public typealias ResponseFree = @convention(c) (UnsafeMutablePointer<CChar>?) -> Void

    public let runtimeDeferInboxWork: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32
    public let runtimeResolveInboxWork: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?, Bool, UnsafePointer<CChar>?) -> Int32
    public let runtimePostLocalInboxMessage: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int64
    public let runtimeReadAsyncInbox: @convention(c) (OpaquePointer?, Int32) -> UnsafeMutablePointer<CChar>?
    public let stringFree: @convention(c) (UnsafeMutablePointer<CChar>?) -> Void
    public let runtimeAcknowledgeAsyncInbox: @convention(c) (OpaquePointer?, Int64) -> Int64
    public let runtimeLastError: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let installWasmExecutor: @convention(c) (WasmExecute?, ResponseFree?) -> Int32
    public let wasmExecute: WasmExecute
    public let wasmResponseFree: ResponseFree
    public let installWebRenderer: @convention(c) (WebRender?, ResponseFree?) -> Int32
    public let webRender: WebRender
    public let webResponseFree: ResponseFree
    public let runtimeNew: @convention(c) (UnsafePointer<CChar>?, UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?) -> OpaquePointer?
    public let runtimeFree: RuntimeFree
    public let runtimeSubmit: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32
    public let runtimeTakeUndeliveredSteers: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeDrainEvents: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeCursor: @convention(c) (OpaquePointer?) -> Int64
    public let runtimeSetCursor: @convention(c) (OpaquePointer?, Int64) -> Void
    public let runtimeCheckpoint: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeSessionRecap: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeSessionBriefing: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeGoalCreate: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    public let runtimeGoalStatus: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeGoalAudit: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeGoalStop: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeDiffWalkthrough: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    public let runtimeToolNames: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeResolveApproval: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, Bool) -> Int32
    public let runtimeResolveQuestion: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32
    public let runtimeResolvePlan: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, Bool) -> Int32
    public let runtimePendingApprovals: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeInterrupt: @convention(c) (OpaquePointer?) -> Void
    public let runtimeSteer: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32
    public let runtimePendingCredentials: @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?
    public let runtimeResolveCredential: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32
    public let runtimeUpdateCloudflareCredential: @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32
    public let conversationFork: JSONCall
    public let cloudProvisionWorkspace: JSONCall
    public let cloudStartRun: JSONCall
    public let cloudResumeEventsSince: JSONCall
    public let handoffBegin: JSONCall
    public let handoffConfirmQuiesced: JSONCall
    public let handoffIsInFlight: JSONCall
    public let handoffClear: JSONCall
    public let sessionPackageExport: JSONCall
    public let sessionPackageDecode: JSONCall
    public let handoffResumeAtDestination: JSONCall
    public let memoryList: JSONCall
    public let memoryDelete: JSONCall
    public let memoryWrite: JSONCall
    public let memorySetPinned: JSONCall
    public let auditLogRead: JSONCall
    public let skillsCatalogList: JSONCall
    public let skillsCatalogSearch: JSONCall
    public let pinnedContextPin: JSONCall
    public let pinnedContextUnpin: JSONCall
    public let pinnedContextList: JSONCall
    public let backgroundSyncRun: JSONCall
    public let backgroundSyncCancel: @convention(c) (UnsafePointer<CChar>?) -> Int32
    public let journalRepair: @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32
    public let journalCursor: @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int64
    public let journalReplayRange: @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?, Int64, Int64) -> UnsafeMutablePointer<CChar>?
    public let teamFleetImport: JSONCall
    public let teamFleetDispatchAfterUserApproval: JSONCall
    public let teamFleetReceive: JSONCall
    public let teamFleetExecuteNext: JSONCall

    public init(
        runtimeDeferInboxWork: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32,
        runtimeResolveInboxWork: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?, Bool, UnsafePointer<CChar>?) -> Int32,
        runtimePostLocalInboxMessage: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int64,
        runtimeReadAsyncInbox: @escaping @convention(c) (OpaquePointer?, Int32) -> UnsafeMutablePointer<CChar>?,
        stringFree: @escaping @convention(c) (UnsafeMutablePointer<CChar>?) -> Void,
        runtimeAcknowledgeAsyncInbox: @escaping @convention(c) (OpaquePointer?, Int64) -> Int64,
        runtimeLastError: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        installWasmExecutor: @escaping @convention(c) (WasmExecute?, ResponseFree?) -> Int32,
        wasmExecute: @escaping WasmExecute,
        wasmResponseFree: @escaping ResponseFree,
        installWebRenderer: @escaping @convention(c) (WebRender?, ResponseFree?) -> Int32,
        webRender: @escaping WebRender,
        webResponseFree: @escaping ResponseFree,
        runtimeNew: @escaping @convention(c) (UnsafePointer<CChar>?, UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?) -> OpaquePointer?,
        runtimeFree: @escaping RuntimeFree,
        runtimeSubmit: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32,
        runtimeTakeUndeliveredSteers: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeDrainEvents: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeCursor: @escaping @convention(c) (OpaquePointer?) -> Int64,
        runtimeSetCursor: @escaping @convention(c) (OpaquePointer?, Int64) -> Void,
        runtimeCheckpoint: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeSessionRecap: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeSessionBriefing: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeGoalCreate: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?,
        runtimeGoalStatus: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeGoalAudit: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeGoalStop: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeDiffWalkthrough: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?,
        runtimeToolNames: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeResolveApproval: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, Bool) -> Int32,
        runtimeResolveQuestion: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32,
        runtimeResolvePlan: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, Bool) -> Int32,
        runtimePendingApprovals: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeInterrupt: @escaping @convention(c) (OpaquePointer?) -> Void,
        runtimeSteer: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32,
        runtimePendingCredentials: @escaping @convention(c) (OpaquePointer?) -> UnsafeMutablePointer<CChar>?,
        runtimeResolveCredential: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32,
        runtimeUpdateCloudflareCredential: @escaping @convention(c) (OpaquePointer?, UnsafePointer<CChar>?) -> Int32,
        conversationFork: @escaping JSONCall,
        cloudProvisionWorkspace: @escaping JSONCall,
        cloudStartRun: @escaping JSONCall,
        cloudResumeEventsSince: @escaping JSONCall,
        handoffBegin: @escaping JSONCall,
        handoffConfirmQuiesced: @escaping JSONCall,
        handoffIsInFlight: @escaping JSONCall,
        handoffClear: @escaping JSONCall,
        sessionPackageExport: @escaping JSONCall,
        sessionPackageDecode: @escaping JSONCall,
        handoffResumeAtDestination: @escaping JSONCall,
        memoryList: @escaping JSONCall,
        memoryDelete: @escaping JSONCall,
        memoryWrite: @escaping JSONCall,
        memorySetPinned: @escaping JSONCall,
        auditLogRead: @escaping JSONCall,
        skillsCatalogList: @escaping JSONCall,
        skillsCatalogSearch: @escaping JSONCall,
        pinnedContextPin: @escaping JSONCall,
        pinnedContextUnpin: @escaping JSONCall,
        pinnedContextList: @escaping JSONCall,
        backgroundSyncRun: @escaping JSONCall,
        backgroundSyncCancel: @escaping @convention(c) (UnsafePointer<CChar>?) -> Int32,
        journalRepair: @escaping @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32,
        journalCursor: @escaping @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int64,
        journalReplayRange: @escaping @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?, Int64, Int64) -> UnsafeMutablePointer<CChar>?,
        teamFleetImport: @escaping JSONCall,
        teamFleetDispatchAfterUserApproval: @escaping JSONCall,
        teamFleetReceive: @escaping JSONCall,
        teamFleetExecuteNext: @escaping JSONCall
    ) {
        self.runtimeDeferInboxWork = runtimeDeferInboxWork
        self.runtimeResolveInboxWork = runtimeResolveInboxWork
        self.runtimePostLocalInboxMessage = runtimePostLocalInboxMessage
        self.runtimeReadAsyncInbox = runtimeReadAsyncInbox
        self.stringFree = stringFree
        self.runtimeAcknowledgeAsyncInbox = runtimeAcknowledgeAsyncInbox
        self.runtimeLastError = runtimeLastError
        self.installWasmExecutor = installWasmExecutor
        self.wasmExecute = wasmExecute
        self.wasmResponseFree = wasmResponseFree
        self.installWebRenderer = installWebRenderer
        self.webRender = webRender
        self.webResponseFree = webResponseFree
        self.runtimeNew = runtimeNew
        self.runtimeFree = runtimeFree
        self.runtimeSubmit = runtimeSubmit
        self.runtimeTakeUndeliveredSteers = runtimeTakeUndeliveredSteers
        self.runtimeDrainEvents = runtimeDrainEvents
        self.runtimeCursor = runtimeCursor
        self.runtimeSetCursor = runtimeSetCursor
        self.runtimeCheckpoint = runtimeCheckpoint
        self.runtimeSessionRecap = runtimeSessionRecap
        self.runtimeSessionBriefing = runtimeSessionBriefing
        self.runtimeGoalCreate = runtimeGoalCreate
        self.runtimeGoalStatus = runtimeGoalStatus
        self.runtimeGoalAudit = runtimeGoalAudit
        self.runtimeGoalStop = runtimeGoalStop
        self.runtimeDiffWalkthrough = runtimeDiffWalkthrough
        self.runtimeToolNames = runtimeToolNames
        self.runtimeResolveApproval = runtimeResolveApproval
        self.runtimeResolveQuestion = runtimeResolveQuestion
        self.runtimeResolvePlan = runtimeResolvePlan
        self.runtimePendingApprovals = runtimePendingApprovals
        self.runtimeInterrupt = runtimeInterrupt
        self.runtimeSteer = runtimeSteer
        self.runtimePendingCredentials = runtimePendingCredentials
        self.runtimeResolveCredential = runtimeResolveCredential
        self.runtimeUpdateCloudflareCredential = runtimeUpdateCloudflareCredential
        self.conversationFork = conversationFork
        self.cloudProvisionWorkspace = cloudProvisionWorkspace
        self.cloudStartRun = cloudStartRun
        self.cloudResumeEventsSince = cloudResumeEventsSince
        self.handoffBegin = handoffBegin
        self.handoffConfirmQuiesced = handoffConfirmQuiesced
        self.handoffIsInFlight = handoffIsInFlight
        self.handoffClear = handoffClear
        self.sessionPackageExport = sessionPackageExport
        self.sessionPackageDecode = sessionPackageDecode
        self.handoffResumeAtDestination = handoffResumeAtDestination
        self.memoryList = memoryList
        self.memoryDelete = memoryDelete
        self.memoryWrite = memoryWrite
        self.memorySetPinned = memorySetPinned
        self.auditLogRead = auditLogRead
        self.skillsCatalogList = skillsCatalogList
        self.skillsCatalogSearch = skillsCatalogSearch
        self.pinnedContextPin = pinnedContextPin
        self.pinnedContextUnpin = pinnedContextUnpin
        self.pinnedContextList = pinnedContextList
        self.backgroundSyncRun = backgroundSyncRun
        self.backgroundSyncCancel = backgroundSyncCancel
        self.journalRepair = journalRepair
        self.journalCursor = journalCursor
        self.journalReplayRange = journalReplayRange
        self.teamFleetImport = teamFleetImport
        self.teamFleetDispatchAfterUserApproval = teamFleetDispatchAfterUserApproval
        self.teamFleetReceive = teamFleetReceive
        self.teamFleetExecuteNext = teamFleetExecuteNext
    }

    func takeString(_ pointer: UnsafeMutablePointer<CChar>?) -> String? {
        guard let pointer else { return nil }
        defer { stringFree(pointer) }
        return String(cString: pointer)
    }
}
#endif
