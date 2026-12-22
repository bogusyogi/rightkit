// The vault's checks of one `xn--` label (rightkit-password-vault, matcher.rs `canonical_label`): punycode (RFC 3492)
// that decodes, is not all ASCII, holds only allowed lower-case letters of one script (Japanese and Korean mixes apart),
// is not wholly a Latin look-alike, and re-encodes to the same text. The ranges are the vault's own allow-list, so no IDNA
// tables are needed; lower case is judged by Foundation's Unicode data, which may be a different version from the vault's.
// The vault rechecks the exact origin on every fill.
enum IDNLabel {
    /// `label` is a lower-case LDH label.
    static func isCanonical(_ label: [UInt8]) -> Bool {
        let prefix = Array("xn--".utf8)
        guard label.starts(with: prefix) else { return false }
        let payload = Array(label.dropFirst(prefix.count))
        guard let scalars = decode(payload), !scalars.allSatisfy(\.isASCII), areAllowed(scalars) else { return false }
        return encode(scalars) == payload
    }

    // MARK: Characters

    private enum Script {
        case common, latin, greek, cyrillic, armenian, hebrew, arabic, devanagari, thai, hiragana, katakana, han, hangul
    }

    private static func script(of value: UInt32) -> Script? {
        switch value {
        case 0x2D, 0x30...0x39: return .common
        case 0x131, 0x138, 0x17F: return nil
        case 0x61...0x7A, 0xDF...0xF6, 0xF8...0xFF, 0x100...0x17F, 0x1E00...0x1EFF: return .latin
        case 0x3AC...0x3CE: return .greek
        case 0x430...0x45F, 0x490...0x4F9, 0x500...0x52F: return .cyrillic
        case 0x561...0x586: return .armenian
        case 0x5D0...0x5EA: return .hebrew
        case 0x621...0x63A, 0x641...0x64A, 0x66E...0x6D3: return .arabic
        case 0x904...0x939, 0x93C...0x94D: return .devanagari
        case 0xE01...0xE3A, 0xE40...0xE4D: return .thai
        case 0x3041...0x3096, 0x309D...0x309E: return .hiragana
        case 0x30A1...0x30FA, 0x30FC...0x30FE: return .katakana
        case 0x3400...0x4DBF, 0x4E00...0x9FFF: return .han
        case 0xAC00...0xD7A3: return .hangul
        default: return nil
        }
    }

    /// Non-Latin letters that render like a Latin letter in common fonts.
    private static let latinLookalikes: Set<UInt32> = [
        0x430, 0x441, 0x435, 0x43E, 0x440, 0x445, 0x443, 0x456, 0x458, 0x455, 0x4BB, 0x4CF, 0x501, 0x51B, 0x51D,
        0x3BF, 0x3BD, 0x3C1, 0x3B9,
        0x585, 0x57D, 0x581, 0x570, 0x578, 0x566,
    ]

    private static func areAllowed(_ scalars: [Unicode.Scalar]) -> Bool {
        var scripts: Set<Script> = []
        var allLookalike = true
        for scalar in scalars {
            // Compared scalar by scalar: `String ==` would accept a canonically equivalent mapping.
            guard scalar.properties.lowercaseMapping.unicodeScalars.elementsEqual([scalar]),
                  let script = script(of: scalar.value)
            else { return false }
            if script != .common { scripts.insert(script) }
            if !latinLookalikes.contains(scalar.value) { allLookalike = false }
        }
        let japanese = scripts.isSubset(of: [.han, .hiragana, .katakana])
        let korean = scripts.isSubset(of: [.han, .hangul])
        if scripts.count > 1 && !japanese && !korean { return false }
        let confusable = scripts == [.cyrillic] || scripts == [.greek] || scripts == [.armenian]
        return !(confusable && allLookalike)
    }

    // MARK: Punycode

    private static let base: UInt32 = 36
    private static let tMin: UInt32 = 1
    private static let tMax: UInt32 = 26
    private static let skew: UInt32 = 38
    private static let damp: UInt32 = 700
    private static let initialBias: UInt32 = 72
    private static let initialN: UInt32 = 128

    private static func adapt(_ delta: UInt32, _ points: UInt32, first: Bool) -> UInt32 {
        var delta = first ? delta / damp : delta / 2
        delta += delta / max(points, 1)
        var k: UInt32 = 0
        while delta > ((base - tMin) * tMax) / 2 {
            delta /= base - tMin
            k += base
        }
        return k + (base - tMin + 1) * delta / (delta + skew)
    }

    private static func threshold(_ k: UInt32, _ bias: UInt32) -> UInt32 {
        if k <= bias { return tMin }
        if k >= bias + tMax { return tMax }
        return k - bias
    }

    private static func sum(_ a: UInt32, _ b: UInt32) -> UInt32? {
        let (value, overflow) = a.addingReportingOverflow(b)
        return overflow ? nil : value
    }

    private static func product(_ a: UInt32, _ b: UInt32) -> UInt32? {
        let (value, overflow) = a.multipliedReportingOverflow(by: b)
        return overflow ? nil : value
    }

    /// The payload of an `xn--` label. Lower-case input only.
    private static func decode(_ input: [UInt8]) -> [Unicode.Scalar]? {
        let delimiter = input.lastIndex(of: 0x2D)
        let basic = delimiter.map { input[..<$0] } ?? []
        var rest = (delimiter.map { input[($0 + 1)...] } ?? input[...]).makeIterator()
        guard basic.allSatisfy({ $0 < 0x80 }) else { return nil }
        var output = basic.map { Unicode.Scalar($0) }
        var n = initialN
        var i: UInt32 = 0
        var bias = initialBias
        var next = rest.next()
        while next != nil {
            let oldI = i
            var w: UInt32 = 1
            var k = base
            while true {
                guard let byte = next else { return nil }
                next = rest.next()
                let digit: UInt32
                switch byte {
                case 0x61...0x7A: digit = UInt32(byte - 0x61)
                case 0x30...0x39: digit = UInt32(byte - 0x30) + 26
                default: return nil
                }
                guard let step = product(digit, w), let advanced = sum(i, step) else { return nil }
                i = advanced
                let t = threshold(k, bias)
                if digit < t { break }
                guard let wider = product(w, base - t), let higher = sum(k, base) else { return nil }
                w = wider
                k = higher
            }
            let length = UInt32(output.count) + 1
            bias = adapt(i - oldI, length, first: oldI == 0)
            guard let moved = sum(n, i / length) else { return nil }
            n = moved
            i %= length
            guard let scalar = Unicode.Scalar(n), Int(i) <= output.count else { return nil }
            output.insert(scalar, at: Int(i))
            i += 1
        }
        return output
    }

    /// The canonical payload for `scalars`, without the `xn--` prefix.
    private static func encode(_ scalars: [Unicode.Scalar]) -> [UInt8]? {
        var out = scalars.filter(\.isASCII).map { UInt8($0.value) }
        let basic = UInt32(out.count)
        let total = UInt32(scalars.count)
        var handled = basic
        if basic > 0 { out.append(0x2D) }
        var n = initialN
        var delta: UInt32 = 0
        var bias = initialBias
        while handled < total {
            guard let m = scalars.map(\.value).filter({ $0 >= n }).min(),
                  let step = product(m - n, handled + 1), let advanced = sum(delta, step)
            else { return nil }
            delta = advanced
            n = m
            for c in scalars.map(\.value) {
                if c < n {
                    guard let counted = sum(delta, 1) else { return nil }
                    delta = counted
                }
                if c == n {
                    var q = delta
                    var k = base
                    while true {
                        let t = threshold(k, bias)
                        if q < t { break }
                        out.append(digit(t + (q - t) % (base - t)))
                        q = (q - t) / (base - t)
                        k += base
                    }
                    out.append(digit(q))
                    bias = adapt(delta, handled + 1, first: handled == basic)
                    delta = 0
                    handled += 1
                }
            }
            guard let counted = sum(delta, 1), let higher = sum(n, 1) else { return nil }
            delta = counted
            n = higher
        }
        return out
    }

    /// `value` is below 36: 0...25 are letters, 26...35 digits.
    private static func digit(_ value: UInt32) -> UInt8 {
        value < 26 ? 0x61 + UInt8(value) : 0x30 + UInt8(value - 26)
    }
}
