import Testing
@testable import RightKitLicense

@Test func aLicenceTokenFieldEmptiesOnSuccessAndReportsARefusal() {
    var entry = LicenseTokenEntry()
    #expect(!entry.showsRefusal(isLicensed: false))
    entry.input = "bad"
    entry.activate { _ in false }
    #expect(entry.input == "bad")
    #expect(entry.showsRefusal(isLicensed: false))
    var applied = ""
    entry.input = "good"
    entry.activate {
        applied = $0
        return true
    }
    #expect(applied == "good")
    #expect(entry.input.isEmpty)
    #expect(!entry.showsRefusal(isLicensed: true))
    entry.input = "typed"
    entry.clear()
    #expect(entry.input.isEmpty)
    #expect(!entry.showsRefusal(isLicensed: false))
}

@Test func theStoreIsGivenTheTokenBeforeItIsAskedForClaims() {
    var entry = LicenseTokenEntry()
    var stored: String?
    entry.input = "unsigned"
    entry.activate(set: { stored = $0 }, claims: { Optional<String>.none })
    #expect(stored == "unsigned")
    #expect(entry.input == "unsigned")
    #expect(entry.showsRefusal(isLicensed: false))
    stored = nil
    entry.input = "signed"
    entry.activate(set: { stored = $0 }, claims: { stored })
    #expect(entry.input.isEmpty)
}
