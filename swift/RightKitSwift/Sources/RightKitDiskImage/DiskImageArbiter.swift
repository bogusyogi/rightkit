#if os(macOS)
import DiskArbitration
import Foundation

/// A Disk Arbitration step that did not finish, for the host's log.
public enum DiskImageArbiterNotice: Equatable, Sendable {
    case unavailableWaiting
    case unavailableDetaching
    case appearGaveUp(seconds: Int)
    case unmountGaveUp(seconds: Int)
    case ejectGaveUp(seconds: Int)
}

public enum DiskImageArbiter {
    static let appearDeadline: TimeInterval = 10
    static let unmountDeadline: TimeInterval = 15
    static let ejectDeadline: TimeInterval = 15

    private final class Wait {
        let done = DispatchSemaphore(value: 0)
        var succeeded = false
    }

    private static func session(_ queue: DispatchQueue) -> DASession? {
        guard let session = DASessionCreate(kCFAllocatorDefault) else { return nil }
        DASessionSetDispatchQueue(session, queue)
        return session
    }

    private static func finish(_ session: DASession, _ queue: DispatchQueue) {
        DASessionSetDispatchQueue(session, nil)
        queue.sync {}
    }

    public static func waitUntilAppeared(
        mountedAt mount: URL, notice: @Sendable (DiskImageArbiterNotice) -> Void = { _ in }
    ) -> Bool {
        let queue = DispatchQueue(label: "rightkit.diskimage.appear")
        guard let session = session(queue) else {
            notice(.unavailableWaiting)
            return false
        }
        let wait = Wait()
        let match = [kDADiskDescriptionVolumePathKey as String: mount.standardizedFileURL as CFURL] as CFDictionary
        let callback: DADiskAppearedCallback = { _, context in
            guard let context else { return }
            let wait = Unmanaged<Wait>.fromOpaque(context).takeUnretainedValue()
            wait.succeeded = true
            wait.done.signal()
        }
        let appeared = withExtendedLifetime(wait) { () -> Bool in
            DARegisterDiskAppearedCallback(session, match, callback, Unmanaged.passUnretained(wait).toOpaque())
            let outcome = wait.done.wait(timeout: .now() + appearDeadline)
            return outcome == .success && wait.succeeded
        }
        finish(session, queue)
        if !appeared {
            notice(.appearGaveUp(seconds: Int(appearDeadline)))
        }
        return appeared
    }

    public static func detach(
        _ mount: URL, notice: @Sendable (DiskImageArbiterNotice) -> Void = { _ in }
    ) -> Bool {
        let queue = DispatchQueue(label: "rightkit.diskimage.detach")
        guard let session = session(queue) else {
            notice(.unavailableDetaching)
            return false
        }
        defer { finish(session, queue) }
        guard let volume = DADiskCreateFromVolumePath(kCFAllocatorDefault, session, mount as CFURL) else {
            return !FileManager.default.fileExists(atPath: mount.path)
        }
        let whole = DADiskCopyWholeDisk(volume)

        let unmount = Wait()
        let unmountDone: DADiskUnmountCallback = { _, dissenter, context in
            guard let context else { return }
            let wait = Unmanaged<Wait>.fromOpaque(context).takeUnretainedValue()
            wait.succeeded = dissenter == nil
            wait.done.signal()
        }
        let unmounted = withExtendedLifetime(unmount) { () -> Bool in
            DADiskUnmount(volume, DADiskUnmountOptions(kDADiskUnmountOptionDefault), unmountDone,
                          Unmanaged.passUnretained(unmount).toOpaque())
            return unmount.done.wait(timeout: .now() + unmountDeadline) == .success && unmount.succeeded
        }
        guard unmounted else {
            notice(.unmountGaveUp(seconds: Int(unmountDeadline)))
            return false
        }
        guard let whole else { return true }

        let eject = Wait()
        let ejectDone: DADiskEjectCallback = { _, dissenter, context in
            guard let context else { return }
            let wait = Unmanaged<Wait>.fromOpaque(context).takeUnretainedValue()
            wait.succeeded = dissenter == nil
            wait.done.signal()
        }
        let ejected = withExtendedLifetime(eject) { () -> Bool in
            DADiskEject(whole, DADiskEjectOptions(kDADiskEjectOptionDefault), ejectDone,
                        Unmanaged.passUnretained(eject).toOpaque())
            return eject.done.wait(timeout: .now() + ejectDeadline) == .success && eject.succeeded
        }
        if !ejected {
            notice(.ejectGaveUp(seconds: Int(ejectDeadline)))
        }
        return ejected
    }
}
#endif
