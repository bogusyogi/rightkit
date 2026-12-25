import XCTest
@testable import RightKitToolHosts

/// The limits `WasmComputeHost` decides without an engine. Growth at run time and a module that
/// never returns need the host's engine, so the host app's journeys cover those.
final class WasmComputeRulesTests: XCTestCase {
    private let header: [UInt8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]

    private func assertRefused(
        _ sections: [UInt8], _ expected: WasmComputeHost.Failure, line: UInt = #line
    ) {
        XCTAssertThrowsError(
            try WasmComputeHost.requireBoundedDeclarations(header + sections), line: line
        ) { error in
            XCTAssertEqual(error as? WasmComputeHost.Failure, expected, line: line)
        }
    }

    func testMemoryGrowthStopsAtTheRequestedCeiling() {
        let limits = WasmGrowthLimits(maxMemoryBytes: 131_072)
        XCTAssertTrue(limits.allowsMemory(to: 131_072))
        XCTAssertFalse(limits.allowsMemory(to: 131_073))
        XCTAssertFalse(limits.allowsMemory(to: Int.max))
        XCTAssertFalse(limits.allowsMemory(to: -1))
    }

    func testTableGrowthStopsAtTheElementCeiling() {
        let limits = WasmGrowthLimits(maxMemoryBytes: 1)
        XCTAssertTrue(limits.allowsTable(to: WasmComputeHost.maxTableElements))
        XCTAssertFalse(limits.allowsTable(to: WasmComputeHost.maxTableElements + 1))
        XCTAssertFalse(limits.allowsTable(to: -1))
    }

    func testFuelExhaustionIsReadFromTheTrapText() {
        XCTAssertTrue(WasmTrap(description: "Trap: out of fuel").isOutOfFuel)
        XCTAssertFalse(WasmTrap(description: "Trap: unreachable").isOutOfFuel)
    }

    func testDeclarationsAtTheCeilingsPass() throws {
        // A table section counting 16 and a memory section counting 1.
        try WasmComputeHost.requireBoundedDeclarations(header + [0x04, 0x01, 0x10, 0x05, 0x01, 0x01])
    }

    func testTooManyDeclarationsAreRefused() {
        let memories = WasmComputeHost.Failure.sandboxRejected("module declares more than 1 memory")
        let tables = WasmComputeHost.Failure.sandboxRejected("module declares more than 16 tables")
        assertRefused([0x05, 0x05, 0x02, 0x00, 0x01, 0x00, 0x01], memories)
        assertRefused([0x05, 0x01, 0x01, 0x05, 0x01, 0x01], memories)
        assertRefused([0x04, 0x01, 0x11], tables)
        assertRefused([0x04, 0x01, 0x01, 0x04, 0x01, 0x10], tables)
    }

    func testAnUnreadableSizeOrCountIsRefused() {
        let size = WasmComputeHost.Failure.invalidModule("unreadable section size")
        let count = WasmComputeHost.Failure.invalidModule("unreadable section count")
        // A section longer than the module, and a size wider than 32 bits.
        assertRefused([0x05, 0x20, 0x01], size)
        assertRefused([0x05, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F], size)
        // A count wider than 32 bits, and one that never ends.
        assertRefused([0x04, 0x05, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F], count)
        assertRefused([0x05, 0x01, 0x80], count)
    }
}
