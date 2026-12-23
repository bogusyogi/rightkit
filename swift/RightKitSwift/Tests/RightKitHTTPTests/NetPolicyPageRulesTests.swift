import Foundation
import Testing

@testable import RightKitHTTP

private struct PageResolver: HostResolving {
    var addresses: [String]
    func resolve(host: String) async throws -> [String] { addresses }
}

@Test func pageRulesAcceptPublicHosts() {
    let accepted = [
        "example.com", "example.com.", ".example.com", "sub.example.co.uk", "printer.lan.example.com", "local.example.com",
        "intranet.corp", "8.8.8.8", "1.1.1.1", "134744072", "0x08.8.8.8", "100.63.255.255", "100.128.0.1", "169.253.0.1",
        "172.15.0.1", "172.32.0.1", "192.0.1.1", "192.167.1.1", "223.255.255.255",
        // Not treated as local by these rules.
        "192.0.2.1", "198.18.0.1", "198.51.100.1", "203.0.113.1", "2001:db8::1", "2001::1", "fec0::1",
        // Not an address, so a dotted name.
        "256.256.256.256", "1.2.3.4.5",
        "2606:4700::1111", "[2606:4700::1111]", "::ffff:8.8.8.8",
    ]
    for host in accepted { #expect(NetPolicy.isPublicPageHost(host), "\(host)") }
}

@Test func pageRulesRefuseLocalHosts() {
    let refused = [
        "", ".", "[]", "localhost", "localhost.", "intranet", "a.localhost", "printer.local", "printer.local.",
        "metadata.google.internal", "nas.lan", "router.home.arpa", "box.localdomain",
        "%31%32%37.0.0.1", "exa%mple.com", "fe80::1%en0",
        "0", "8", "0.0.0.0", "127.0.0.1", "127.0.0.1.", "127.1", "2130706433", "0x7f.1", "0177.0.0.1",
        "10.0.0.1", "100.64.0.1", "100.127.255.255", "169.254.169.254", "172.16.0.1", "172.31.255.255",
        "192.0.0.1", "192.168.1.1", "224.0.0.1", "240.0.0.1", "255.255.255.255",
        "::", "::1", "[::1]", "::8.8.8.8", "fc00::1", "fd00:ec2::254", "fe80::1", "ff02::1",
        "64:ff9b::808:808", "64:ff9b:1::1", "2002:808:808::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1",
        "::ffff:169.254.169.254", "not:an:address", "example.com:80",
    ]
    for host in refused { #expect(!NetPolicy.isPublicPageHost(host), "\(host)") }
}

@Test func pageRulesJudgeWholeURLs() {
    let accepted = [
        "http://example.com", "https://example.com/a", "HTTPS://EXAMPLE.COM", "http://example.com:8080/",
        "http://user:secret@example.com/", "https://8.8.8.8/", "https://[2606:4700::1111]/",
    ]
    for text in accepted { #expect(NetPolicy.publicPages.isAllowed(URL(string: text)!), "\(text)") }
    let refused = [
        "ftp://example.com", "file:///etc/hosts", "ws://example.com", "mailto:a@example.com", "example.com", "https:///path",
        "http://LOCALHOST/", "http://NAS.LAN/", "http://intranet/", "http://127.1/", "http://[::1]/",
        "http://user@127.0.0.1/", "http://169.254.169.254/latest",
    ]
    for text in refused { #expect(!NetPolicy.publicPages.isAllowed(URL(string: text)!), "\(text)") }
}

@Test func pageRulesLeaveOtherPoliciesUnchanged() {
    #expect(NetPolicy().rules == .endpoint)
    #expect(NetPolicy.allowingLocalNetworks.rules == .endpoint)
    #expect(!NetPolicy.publicOnly.isAllowed(URL(string: "http://example.com")!))
    #expect(NetPolicy.publicOnly.isAllowed(URL(string: "https://intranet/")!))
}

@Test func pageRulesRefuseANameThatResolvesLocally() async throws {
    let url = URL(string: "http://example.com")!
    try await NetPolicy.publicPages.vet(url, resolver: PageResolver(addresses: ["93.184.216.34"]))
    await #expect(throws: HTTPError.self) {
        try await NetPolicy.publicPages.vet(url, resolver: PageResolver(addresses: ["93.184.216.34", "10.0.0.1"]))
    }
}
