#if DEBUG && !os(watchOS) // developer-only on-device measurement; never in a release build
import CoreML
import Foundation

/// Where Core ML places one stage's operations, plus prediction timings for every installed stage,
/// written as JSON to `reportURL`.
public enum ComputePlanSummary {
    /// Returns a one-line device-count summary. `computeUnits` is `cpu`, `cpugpu`, `all` or nil for the
    /// Neural Engine route.
    public static func run(
        modelID: String,
        modelDirectory: URL,
        computeUnits argument: String?,
        planStage: String = "AudioEncoder",
        stages: [String] = ["AudioEncoder", "TextDecoder", "Joint", "MelSpectrogram"],
        reportURL: URL
    ) async throws -> String {
        guard #available(iOS 17.4, macOS 14.4, *) else {
            throw NSError(domain: "probe", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "MLComputePlan needs iOS 17.4+"])
        }
        let computeUnits: MLComputeUnits
        switch argument {
        case "cpu": computeUnits = .cpuOnly
        case "cpugpu": computeUnits = .cpuAndGPU
        case "all": computeUnits = .all
        default: computeUnits = .cpuAndNeuralEngine
        }

        let start = CFAbsoluteTimeGetCurrent()
        let plan = try await CoreMLModelLoader.loadComputePlan(
            stageAt: modelDirectory.appendingPathComponent("\(planStage).mlmodelc"),
            computeUnits: computeUnits)
        let loadS = CFAbsoluteTimeGetCurrent() - start

        guard case let .program(program) = plan.modelStructure else {
            throw NSError(domain: "probe", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "not an ML program"])
        }

        var counts: [String: Int] = [:]
        var cost: [String: Double] = [:]
        var nonANE: [String: Int] = [:]
        for (_, function) in program.functions {
            for op in function.block.operations {
                let dev: String
                switch plan.deviceUsage(for: op)?.preferred {
                case .cpu: dev = "cpu"
                case .gpu: dev = "gpu"
                case .neuralEngine: dev = "ane"
                case nil: dev = "unassigned"
                @unknown default: dev = "other"
                }
                counts[dev, default: 0] += 1
                cost[dev, default: 0] += plan.estimatedCost(of: op)?.weight ?? 0
                if dev != "ane", dev != "unassigned" {
                    nonANE[op.operatorName, default: 0] += 1
                }
            }
        }

        var bench: [String: Any] = [:]
        for stage in stages {
            let stageURL = modelDirectory.appendingPathComponent("\(stage).mlmodelc")
            guard FileManager.default.fileExists(atPath: stageURL.path) else { continue }
            do {
                let m = try await CoreMLModelLoader.load(stageAt: stageURL, computeUnits: computeUnits)
                var features: [String: MLFeatureValue] = [:]
                for (name, desc) in m.modelDescription.inputDescriptionsByName {
                    guard let c = desc.multiArrayConstraint else { continue }
                    features[name] = MLFeatureValue(multiArray: try MLMultiArray(shape: c.shape, dataType: c.dataType))
                }
                let provider = try MLDictionaryFeatureProvider(dictionary: features)
                for _ in 0..<3 { _ = try await m.prediction(from: provider) }
                var times: [Double] = []
                for _ in 0..<20 {
                    let t = CFAbsoluteTimeGetCurrent()
                    _ = try await m.prediction(from: provider)
                    times.append((CFAbsoluteTimeGetCurrent() - t) * 1000)
                }
                times.sort()
                bench[stage] = ["median_ms": (times[times.count / 2] * 10).rounded() / 10,
                                "min_ms": (times[0] * 10).rounded() / 10]
            } catch {
                bench[stage] = ["error": error.localizedDescription]
            }
        }

        let report: [String: Any] = [
            "device_model": SpeechBenchSupport.deviceModel(),
            "os": ProcessInfo.processInfo.operatingSystemVersionString,
            "model": modelID,
            "computeUnits": argument ?? "ane",
            "plan_load_s": (loadS * 10).rounded() / 10,
            "op_counts": counts,
            "cost_share": cost.mapValues { ($0 * 10_000).rounded() / 10_000 },
            "non_ane_ops": nonANE.sorted { $0.value > $1.value }.prefix(15)
                .map { ["op": $0.key, "n": $0.value] },
            "bench": bench,
        ]
        try FileManager.default.createDirectory(
            at: reportURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        let data = try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
        try data.write(to: reportURL, options: .atomic)
        let ane = counts["ane"] ?? 0
        let cpu = counts["cpu"] ?? 0
        let gpu = counts["gpu"] ?? 0
        return "ane \(ane) / cpu \(cpu) / gpu \(gpu), load \(Int(loadS))s"
    }
}
#endif
