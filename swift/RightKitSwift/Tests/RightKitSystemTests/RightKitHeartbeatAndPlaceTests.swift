#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitHeartbeatAndPlaceTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 10_000)

    private func child(_ pid: pid_t, age: TimeInterval) -> RightKitKernelProcess {
        RightKitKernelProcess(pid: pid, path: "/x/child", start: now.addingTimeInterval(-age), parentPID: 1)
    }

    private func watch() -> RightKitHeartbeatWatch {
        RightKitHeartbeatWatch(file: URL(fileURLWithPath: "/nowhere"), executableSuffix: "child")
    }

    func testAnOldBeatOfTheChildIsAStall() {
        var watch = watch()
        let children = [child(7, age: 500)]
        XCTAssertEqual(watch.judge(age: 90, writer: 7, list: { _ in children }, now: now), .fine)
        XCTAssertEqual(watch.judge(age: 91, writer: 7, list: { _ in children }, now: now), .stalled(age: 91, pid: 7))
        XCTAssertEqual(watch.judge(age: 91, writer: 7, list: { _ in [child(7, age: 30)] }, now: now), .fine)
    }

    func testABeatOfSomethingElseIsReportedOncePerCooldown() {
        var watch = watch()
        let children = [child(9, age: 500), child(7, age: 400)]
        XCTAssertEqual(
            watch.judge(age: 120, writer: 3, list: { _ in children }, now: now),
            .writtenByOther(age: 120, writer: 3, child: 7))
        XCTAssertEqual(watch.judge(age: 125, writer: 3, list: { _ in children }, now: now.addingTimeInterval(5)), .fine)
    }

    @MainActor
    private final class Card: RightKitPlaceCard {
        var holds = false
        var choices: [Int] = []
        var lost = 0
        func handlesCard() -> Bool { holds }
        func handleCardChoice(_ choice: Int) { choices.append(choice) }
        func handleCardHover(_ on: Bool) {}
        func slotChanged() { lost += 1 }
    }

    @MainActor
    func testTheFirstHolderAnswersAndOnlyADrawnCardTakesThePlace() {
        let first = Card(), second = Card()
        var room = false
        let place = RightKitCardPlace<String, Int>(cards: [first, second]) { _ in room }
        XCTAssertFalse(place.choose(1))
        second.holds = true
        XCTAssertTrue(place.choose(2))
        first.holds = true
        XCTAssertTrue(place.choose(3))
        XCTAssertEqual(first.choices, [3])
        XCTAssertEqual(second.choices, [2])
        XCTAssertFalse(place.present("a", takingFrom: [first]))
        XCTAssertEqual(first.lost, 0)
        room = true
        XCTAssertTrue(place.present("a", takingFrom: [first]))
        XCTAssertEqual(first.lost, 1)
    }
}
#endif
