// Bounded, import-free WebAssembly compute for an engine tool. The host supplies the Wasm engine.
import Darwin
import Foundation

/// The growth ceiling for one run. Only `WasmComputeHost` creates one; a sandbox asks it before
/// every memory or table growth.
public struct WasmGrowthLimits: Sendable {
    let maxMemoryBytes: UInt64

    public func allowsMemory(to desired: Int) -> Bool {
        desired >= 0 && UInt64(desired) <= maxMemoryBytes
    }

    public func allowsTable(to desired: Int) -> Bool {
        desired >= 0 && desired <= WasmComputeHost.maxTableElements
    }
}

/// A trap the engine raised while instantiating or running a module.
public struct WasmTrap: Sendable {
    let description: String
    let isOutOfFuel: Bool

    /// `description` is the engine's own trap text. Fuel exhaustion is known by the words WasmKit
    /// opens it with.
    public init(description: String) {
        self.description = description
        isOutOfFuel = description.hasPrefix("Trap: out of fuel")
    }
}

/// One run's Wasm engine and store. No requirement has a default: a sandbox that leaves out a limit
/// does not compile. The engine must meter fuel, honour interruption and bounds-check memory.
public protocol WasmComputeSandbox {
    associatedtype Module
    associatedtype Values

    init(maxStackBytes: Int)
    /// Refuse every growth that `limits` refuses.
    func limitGrowth(_ limits: WasmGrowthLimits)
    /// Trap once this much fuel is spent.
    func setFuel(_ fuel: UInt64)
    /// Arm interruption and return the call that traps the running module from another thread.
    func armInterrupt() -> @Sendable () -> Void
    func parse(_ bytes: [UInt8]) throws -> Module
    func hasImports(_ module: Module) -> Bool
    /// Instantiate, then call the zero-argument export. Nil when the module does not export it.
    func runExport(named name: String, of module: Module) throws -> Values?
    /// Nil when the error is not a trap.
    func trap(from error: any Error) -> WasmTrap?
}

public enum WasmComputeHost {
    public static let maxMemoryBytes: UInt64 = 64 * 1024 * 1024
    public static let maxFuel: UInt64 = 10_000_000
    public static let maxWallTimeMs: UInt64 = 30_000
    public static let maxModuleBytes = 2 * 1024 * 1024
    public static let maxMemories = 1
    public static let maxTables = 16
    public static let maxTableElements = 16_384
    public static let maxStackBytes = 256 * 1024

    public enum Failure: Error, Equatable, Sendable {
        case requestMissing
        case invalidBounds(String)
        case invalidModule(String)
        case sandboxRejected(String)
        case fuelExhausted
        case timeLimitExceeded
        case executionFailed(String)

        public static func defaultMessage(_ failure: Failure) -> String {
            switch failure {
            case .requestMissing: return "request_json is required"
            case .invalidBounds(let message): return "WASM compute bounds are invalid: \(message)"
            case .invalidModule(let message): return "WASM compute module is invalid: \(message)"
            case .sandboxRejected(let message): return "WASM compute sandbox rejected module: \(message)"
            case .fuelExhausted: return "WASM compute exhausted its fuel limit."
            case .timeLimitExceeded: return "WASM compute exceeded its wall-time limit."
            case .executionFailed(let message): return "WASM compute failed: \(message)"
            }
        }
    }

    /// The engine's C callback: request JSON in, response JSON out. The caller releases the
    /// response with `free`.
    public static func respond<Sandbox: WasmComputeSandbox>(
        to requestJSON: UnsafePointer<CChar>?,
        using sandbox: Sandbox.Type,
        export: String,
        message: (Failure) -> String = Failure.defaultMessage
    ) -> UnsafeMutablePointer<CChar>? {
        guard let requestJSON else {
            return response(["ok": false, "error": message(.requestMissing)])
        }
        do {
            let request = try JSONDecoder().decode(
                Request.self,
                from: Data(String(cString: requestJSON).utf8)
            )
            try requireBounds(request)
            let output = try execute(request, using: sandbox, export: export)
            return response(["ok": true, "output_base64": output.base64EncodedString()])
        } catch let failure as Failure {
            return response(["ok": false, "error": message(failure)])
        } catch {
            return response(["ok": false, "error": error.localizedDescription])
        }
    }

    public static func free(_ responseJSON: UnsafeMutablePointer<CChar>?) {
        Darwin.free(responseJSON)
    }

    private struct Request: Decodable {
        let moduleBase64: String
        let inputBase64: String
        let maxMemoryBytes: UInt64
        let maxFuel: UInt64
        let maxWallTimeMs: UInt64

        enum CodingKeys: String, CodingKey {
            case moduleBase64 = "module_base64"
            case inputBase64 = "input_base64"
            case maxMemoryBytes = "max_memory_bytes"
            case maxFuel = "max_fuel"
            case maxWallTimeMs = "max_wall_time_ms"
        }
    }

    private static func requireBounds(_ request: Request) throws {
        guard (1...maxMemoryBytes).contains(request.maxMemoryBytes) else {
            throw Failure.invalidBounds("maxMemoryBytes must be between 1 and \(maxMemoryBytes)")
        }
        guard (1...maxFuel).contains(request.maxFuel) else {
            throw Failure.invalidBounds("maxFuel must be between 1 and \(maxFuel)")
        }
        guard (1...maxWallTimeMs).contains(request.maxWallTimeMs) else {
            throw Failure.invalidBounds("maxWallTimeMs must be between 1 and \(maxWallTimeMs)")
        }
        guard !request.moduleBase64.isEmpty else {
            throw Failure.invalidModule("moduleBase64 is required")
        }
    }

    private static func execute<Sandbox: WasmComputeSandbox>(
        _ request: Request, using: Sandbox.Type, export: String
    ) throws -> Data {
        let moduleData = try validatedModuleData(request)

        let sandbox = Sandbox(maxStackBytes: maxStackBytes)
        sandbox.limitGrowth(WasmGrowthLimits(maxMemoryBytes: request.maxMemoryBytes))
        sandbox.setFuel(request.maxFuel)
        let interrupt = sandbox.armInterrupt()
        let wallTime = Int(request.maxWallTimeMs)
        let expiry = ContinuousClock.now.advanced(by: .milliseconds(wallTime))
        let deadline = WallDeadline()
        let timer = DispatchWorkItem {
            deadline.markExpired()
            interrupt()
        }
        DispatchQueue.global(qos: .userInitiated).asyncAfter(
            deadline: .now() + .milliseconds(wallTime),
            execute: timer
        )
        defer { timer.cancel() }

        do {
            let module = try sandbox.parse(Array(moduleData))
            guard !deadline.isExpired, ContinuousClock.now < expiry else { throw Failure.timeLimitExceeded }
            guard !sandbox.hasImports(module) else {
                throw Failure.sandboxRejected("imports are prohibited")
            }
            return try run(module, export: export, in: sandbox, deadline: deadline)
        } catch let failure as Failure {
            throw failure
        } catch {
            throw Failure.executionFailed(String(describing: error))
        }
    }

    private static func validatedModuleData(_ request: Request) throws -> Data {
        guard request.inputBase64.isEmpty else {
            throw Failure.sandboxRejected(
                "input ABI is not enabled; only zero-argument built-in compute modules are accepted")
        }
        guard let moduleData = Data(base64Encoded: request.moduleBase64) else {
            throw Failure.invalidModule("moduleBase64 is not valid base64")
        }
        guard moduleData.count <= maxModuleBytes else {
            throw Failure.invalidModule("module exceeds \(maxModuleBytes) bytes")
        }
        guard moduleData.starts(with: [0x00, 0x61, 0x73, 0x6D]) else {
            throw Failure.invalidModule("missing WebAssembly binary header")
        }
        try requireBoundedDeclarations(Array(moduleData))
        return moduleData
    }

    /// Refuses more memories or tables than the ceilings, and any size or count it cannot read.
    static func requireBoundedDeclarations(_ bytes: [UInt8]) throws {
        var offset = 8
        var memories = 0
        var tables = 0
        while offset < bytes.count {
            let section = bytes[offset]
            offset += 1
            guard let size = unsignedLEB128(bytes, at: &offset), size <= bytes.count - offset else {
                throw Failure.invalidModule("unreadable section size")
            }
            var cursor = offset
            offset += size
            guard section == 4 || section == 5 else { continue }
            guard let count = unsignedLEB128(bytes, at: &cursor) else {
                throw Failure.invalidModule("unreadable section count")
            }
            // Compared with what is left under the ceiling, so the running total cannot overflow.
            if section == 4 {
                guard count <= maxTables - tables else {
                    throw Failure.sandboxRejected("module declares more than \(maxTables) tables")
                }
                tables += count
            } else {
                guard count <= maxMemories - memories else {
                    throw Failure.sandboxRejected("module declares more than \(maxMemories) memory")
                }
                memories += count
            }
        }
    }

    /// A WebAssembly u32. Nil when the bytes end early or the number does not fit.
    private static func unsignedLEB128(_ bytes: [UInt8], at offset: inout Int) -> Int? {
        var value: UInt64 = 0
        var shift: UInt64 = 0
        while offset < bytes.count, shift < 35 {
            let byte = bytes[offset]
            offset += 1
            value |= UInt64(byte & 0x7F) << shift
            if byte & 0x80 == 0 { return value <= UInt64(UInt32.max) ? Int(exactly: value) : nil }
            shift += 7
        }
        return nil
    }

    private static func run<Sandbox: WasmComputeSandbox>(
        _ module: Sandbox.Module, export: String, in sandbox: Sandbox, deadline: WallDeadline
    ) throws -> Data {
        do {
            guard let values = try sandbox.runExport(named: export, of: module) else {
                throw Failure.sandboxRejected("module must export \(export)()")
            }
            return Data(String(describing: values).utf8)
        } catch {
            guard let trap = sandbox.trap(from: error) else { throw error }
            if deadline.isExpired { throw Failure.timeLimitExceeded }
            if trap.isOutOfFuel { throw Failure.fuelExhausted }
            throw Failure.executionFailed(trap.description)
        }
    }

    private static func response(_ value: [String: Any]) -> UnsafeMutablePointer<CChar>? {
        guard JSONSerialization.isValidJSONObject(value),
            let data = try? JSONSerialization.data(withJSONObject: value),
            let json = String(data: data, encoding: .utf8)
        else { return nil }
        return strdup(json)
    }

    private final class WallDeadline: @unchecked Sendable {
        private let lock = NSLock()
        private var expired = false

        func markExpired() {
            lock.lock()
            expired = true
            lock.unlock()
        }

        var isExpired: Bool {
            lock.lock()
            defer { lock.unlock() }
            return expired
        }
    }
}
