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
