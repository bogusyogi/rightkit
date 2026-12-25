import Foundation

public extension ProviderConfiguration {
    /// The App Group id as this platform's entitlement writes it: `<teamID>.<groupID>` on macOS, `groupID` itself
    /// elsewhere. `groupID` is the `group.` id; the host supplies both values.
    static func platformAppGroupID(_ groupID: String, teamID: String) -> String {
        #if os(macOS)
        return appGroupID(groupID, teamID: teamID, teamPrefixed: true)
        #else
        return appGroupID(groupID, teamID: teamID, teamPrefixed: false)
        #endif
    }

    internal static func appGroupID(_ groupID: String, teamID: String, teamPrefixed: Bool) -> String {
        teamPrefixed ? "\(teamID).\(groupID)" : groupID
    }
}
