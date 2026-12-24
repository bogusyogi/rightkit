#if os(iOS) || os(watchOS)
import Foundation
import HealthKit

public enum HealthReadError: Error, Sendable, Equatable {
    case inert
    case unavailable
    case notAuthorised
}

public enum HealthMeasure: String, CaseIterable, Sendable {
    case steps
    case restingHeartRate
    case bodyMass
    case sleepAsleep
    fileprivate var identifier: HKQuantityTypeIdentifier? {
        switch self {
        case .steps: .stepCount
        case .restingHeartRate: .restingHeartRate
        case .bodyMass: .bodyMass
        case .sleepAsleep: nil
        }
    }

    fileprivate var unit: (HKUnit, String)? {
        switch self {
        case .steps: (.count(), "count")
        case .restingHeartRate: (HKUnit.count().unitDivided(by: .minute()), "count/min")
        case .bodyMass: (.gramUnit(with: .kilo), "kg")
        case .sleepAsleep: nil
        }
    }
}

public struct HealthObservation: Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let measure: HealthMeasure
    public let value: Double
    public let unit: String
    public let method: String
    public let sourceID: String
    public let asOf: Date
    public let status: String

    public var description: String { "HealthObservation(\(measure.rawValue))" }
    public var debugDescription: String { description }
}

/// When health may be read: the person's switch (a `UserDefaults` flag under the host's key), the host's own
/// say that its contract for this data is in place, and HealthKit itself.
public struct HealthGate: Sendable {
    public let enabledKey: String
    public let contractLanded: Bool

    public init(enabledKey: String, contractLanded: Bool) {
        self.enabledKey = enabledKey
        self.contractLanded = contractLanded
    }

    public var enabled: Bool { UserDefaults.standard.bool(forKey: enabledKey) }
    public var active: Bool { enabled && contractLanded && HealthReader.isHealthDataAvailable }
}

/// Reads the latest value of a few measures, and nothing at all unless the host's `isActive` says so.
public struct HealthReader: Sendable {
    private let store = HKHealthStore()
    private let isActive: @Sendable () -> Bool

    public init(isActive: @escaping @Sendable () -> Bool) {
        self.isActive = isActive
    }

    public static var isHealthDataAvailable: Bool { HKHealthStore.isHealthDataAvailable() }

    public func requestAccess() async throws {
        guard isActive() else { throw HealthReadError.inert }
        guard HKHealthStore.isHealthDataAvailable() else { throw HealthReadError.unavailable }
        let types = Set(HealthMeasure.allCases.compactMap(Self.readType))
        do { try await store.requestAuthorization(toShare: [], read: types) } catch { throw HealthReadError.notAuthorised }
    }

    public func latest(_ measure: HealthMeasure, within window: TimeInterval = 7 * 24 * 3600) async throws -> HealthObservation? {
        guard isActive() else { throw HealthReadError.inert }
        switch measure {
        case .sleepAsleep: return try await latestSleep(window: window)
        default: return try await latestQuantity(measure, window: window)
        }
    }

    private static func readType(_ measure: HealthMeasure) -> HKObjectType? {
        if let id = measure.identifier { return HKQuantityType.quantityType(forIdentifier: id) }
        return HKCategoryType.categoryType(forIdentifier: .sleepAnalysis)
    }

    private func latestQuantity(_ measure: HealthMeasure, window: TimeInterval) async throws -> HealthObservation? {
        guard let id = measure.identifier, let type = HKQuantityType.quantityType(forIdentifier: id),
              let (unit, name) = measure.unit else { return nil }
        let since = Date.now.addingTimeInterval(-window)
        let descriptor = HKSampleQueryDescriptor(
            predicates: [.quantitySample(type: type, predicate: HKQuery.predicateForSamples(withStart: since, end: nil))],
            sortDescriptors: [SortDescriptor(\.endDate, order: .reverse)], limit: 1)
        guard let sample = try await descriptor.result(for: store).first else { return nil }
        return HealthObservation(
            measure: measure, value: sample.quantity.doubleValue(for: unit), unit: name,
            method: sample.metadata?[HKMetadataKeyWasUserEntered] as? Bool == true ? "reported" : "measured",
            sourceID: sample.sourceRevision.source.bundleIdentifier, asOf: sample.endDate, status: "final")
    }

    private func latestSleep(window: TimeInterval) async throws -> HealthObservation? {
        guard let type = HKCategoryType.categoryType(forIdentifier: .sleepAnalysis) else { return nil }
        let since = Date.now.addingTimeInterval(-window)
        let descriptor = HKSampleQueryDescriptor(
            predicates: [.categorySample(type: type, predicate: HKQuery.predicateForSamples(withStart: since, end: nil))],
            sortDescriptors: [SortDescriptor(\.endDate, order: .reverse)], limit: 200)
        let samples = try await descriptor.result(for: store)
        let asleep: Set<Int> = [
            HKCategoryValueSleepAnalysis.asleepUnspecified.rawValue, HKCategoryValueSleepAnalysis.asleepCore.rawValue,
            HKCategoryValueSleepAnalysis.asleepDeep.rawValue, HKCategoryValueSleepAnalysis.asleepREM.rawValue,
        ]
        guard let newest = samples.first(where: { asleep.contains($0.value) }) else { return nil }
        let day = Calendar.current.startOfDay(for: newest.endDate)
        let seconds = samples.filter { asleep.contains($0.value) && Calendar.current.startOfDay(for: $0.endDate) == day }
            .reduce(0.0) { $0 + $1.endDate.timeIntervalSince($1.startDate) }
        return HealthObservation(
            measure: .sleepAsleep, value: seconds / 3600, unit: "h", method: "measured",
            sourceID: newest.sourceRevision.source.bundleIdentifier, asOf: newest.endDate, status: "final")
    }
}
#endif
