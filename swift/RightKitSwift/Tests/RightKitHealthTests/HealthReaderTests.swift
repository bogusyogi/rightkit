#if os(iOS) || os(watchOS)
import Foundation
import Testing
@testable import RightKitHealth

@Suite struct HealthReaderTests {
    @Test func healthMeasuresCoverExpectedRawValues() {
        #expect(HealthMeasure.allCases == [.steps, .restingHeartRate, .bodyMass, .sleepAsleep])
        #expect(HealthMeasure.steps.rawValue == "steps")
        #expect(HealthMeasure.restingHeartRate.rawValue == "restingHeartRate")
        #expect(HealthMeasure.bodyMass.rawValue == "bodyMass")
        #expect(HealthMeasure.sleepAsleep.rawValue == "sleepAsleep")
    }

    @Test func inertReaderRefusesAccessAndLatestReadsWithoutTouchingHealthKit() async {
        let reader = HealthReader(isActive: { false })

        await #expect(throws: HealthReadError.inert) {
            try await reader.requestAccess()
        }
        for measure in HealthMeasure.allCases {
            await #expect(throws: HealthReadError.inert) {
                _ = try await reader.latest(measure)
            }
        }
    }

    @Test func healthObservationRedactsNumericValueInDescriptions() {
        let observation = HealthObservation(
            measure: .restingHeartRate,
            value: 62.5,
            unit: "count/min",
            method: "measured",
            sourceID: "com.apple.health",
            asOf: Date(timeIntervalSince1970: 1_700_000_000),
            status: "final"
        )
        #expect(observation.description == "HealthObservation(restingHeartRate)")
        #expect(observation.debugDescription == "HealthObservation(restingHeartRate)")
        #expect(!observation.description.contains("62.5"))
    }

    @Test func healthGateRequiresBothUserSwitchAndLandedContract() {
        let key = "rightkit.tests.health.enabled.\(UUID().uuidString)"
        defer { UserDefaults.standard.removeObject(forKey: key) }

        let unsetGate = HealthGate(enabledKey: key, contractLanded: true)
        #expect(!unsetGate.enabled)
        #expect(!unsetGate.active)

        UserDefaults.standard.set(true, forKey: key)
        let unlandedGate = HealthGate(enabledKey: key, contractLanded: false)
        #expect(unlandedGate.enabled)
        #expect(!unlandedGate.active)
    }
}
#endif
