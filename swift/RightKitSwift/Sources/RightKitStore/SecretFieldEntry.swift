import Foundation

/// A secret typed into a field and saved: the field empties once it is stored and keeps its text when it is not.
public struct SecretFieldEntry: Equatable, Sendable {
    public var value = ""
    public private(set) var errorMessage: String?

    public init() {}

    public mutating func save(_ write: (String) throws -> Void) {
        do {
            try write(value)
            value = ""
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
