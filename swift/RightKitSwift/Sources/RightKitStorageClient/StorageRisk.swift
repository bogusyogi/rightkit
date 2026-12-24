/// How safe a finding or a group is to remove. Only "safe" is safe; every other value needs review.
public enum StorageRisk: Sendable, Equatable {
    case safe, review

    public init(_ risk: String) { self = risk == "safe" ? .safe : .review }
}

extension CleanupAPI.Finding {
    public var riskLevel: StorageRisk { StorageRisk(risk) }
}

extension StorageFindingGroup {
    public var riskLevel: StorageRisk { StorageRisk(risk) }
}
