import Foundation

public enum TerminalOutputSanitizer {
    public static func strip(_ text: String) -> String {
        var stream = Stream()
        return stream.feed(text)
    }

    /// Output as shown on screen: without escape sequences, then cut to `limit` characters.
    public static func display(_ text: String, limit: Int) -> String {
        String(strip(text).prefix(limit))
    }

    private enum State {
        case normal
        case escape
        case csi
        case osc
        case oscEscape
    }

    public struct Stream: Sendable {
        private var state: State = .normal

        public init() {}

        public mutating func feed(_ chunk: String) -> String {
            var out = String.UnicodeScalarView()
            for scalar in chunk.unicodeScalars {
                consume(scalar, into: &out)
            }
            return String(out)
        }

        private mutating func consume(_ scalar: Unicode.Scalar, into out: inout String.UnicodeScalarView) {
            let value = scalar.value
            switch state {
            case .normal:
                if value == 0x1B {
                    state = .escape
                } else {
                    out.append(scalar)
                }
            case .escape:
                if value == 0x5B {
                    state = .csi
                } else if value == 0x5D {
                    state = .osc
                } else {
                    state = .normal
                }
            case .csi:
                if value >= 0x20 && value <= 0x3F {
                    break
                } else if value >= 0x40 && value <= 0x7E {
                    state = .normal
                } else {
                    state = .normal
                    consume(scalar, into: &out)
                }
            case .osc:
                if value == 0x07 {
                    state = .normal
                } else if value == 0x1B {
                    state = .oscEscape
                }
            case .oscEscape:
                if value == 0x5C || value == 0x07 {
                    state = .normal
                } else if value == 0x1B {
                    state = .oscEscape
                } else {
                    state = .osc
                }
            }
        }
    }
}
