import Foundation

/// An Annex B access unit split into what VideoToolbox needs: parameter sets and length-prefixed slices.
struct AnnexBAccessUnit: Equatable {
    var sps: Data?
    var pps: Data?
    var avcc = Data()
    var keyframe = false

    init(_ data: Data) {
        for unit in Self.units(data) {
            guard let header = unit.first else { continue }
            switch header & 0x1F {
            case 7: sps = unit
            case 8: pps = unit
            case 9: continue
            case let type:
                if type == 5 { keyframe = true }
                var length = UInt32(unit.count).bigEndian
                withUnsafeBytes(of: &length) { avcc.append(contentsOf: $0) }
                avcc.append(unit)
            }
        }
    }

    static func units(_ data: Data) -> [Data] {
        let bytes = [UInt8](data)
        var units: [Data] = []
        var start: Int?
        var index = 0
        func close(at end: Int) {
            guard let from = start else { return }
            var to = end
            while to > from, bytes[to - 1] == 0 { to -= 1 }
            if to > from { units.append(Data(bytes[from..<to])) }
        }
        while index + 2 < bytes.count {
            if bytes[index] == 0, bytes[index + 1] == 0, bytes[index + 2] == 1 {
                close(at: index)
                index += 3
                start = index
            } else {
                index += 1
            }
        }
        close(at: bytes.count)
        return units
    }
}
