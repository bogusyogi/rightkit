import Foundation

extension AppleCredentialHelperHost {
    /// The helper's whole process: one request line from stdin, one response line on stdout, and
    /// the response's exit code when it is not zero.
    public func serveStandardInput() {
        let result = respond(toLine: readLine(strippingNewline: true))
        print(result.line)
        fflush(stdout)
        if result.exitCode != 0 { exit(result.exitCode) }
    }
}
