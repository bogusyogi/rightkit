#if os(iOS)
import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

/// Decodes Annex B H.264 with VideoToolbox into sample buffers marked for immediate display.
final class H264Decoder {
    private var session: VTDecompressionSession?
    private var format: CMVideoFormatDescription?
    private var sps: Data?
    private var pps: Data?
    private var needsKeyframe = true

    deinit { invalidate() }

    var dimensions: CGSize? {
        guard let format else { return nil }
        let size = CMVideoFormatDescriptionGetDimensions(format)
        return CGSize(width: Int(size.width), height: Int(size.height))
    }

    func reset() {
        invalidate()
        format = nil
        sps = nil
        pps = nil
        needsKeyframe = true
    }

    func decode(_ data: Data) -> CMSampleBuffer? {
        let unit = AnnexBAccessUnit(data)
        if let nextSPS = unit.sps, let nextPPS = unit.pps, nextSPS != sps || nextPPS != pps || session == nil {
            guard configure(sps: nextSPS, pps: nextPPS) else { return nil }
        }
        if needsKeyframe, !unit.keyframe { return nil }
        guard let session, let format, !unit.avcc.isEmpty,
              let sample = Self.compressedSample(unit.avcc, format: format) else { return nil }
        let output = Output()
        let status = VTDecompressionSessionDecodeFrame(
            session, sampleBuffer: sample, flags: [], infoFlagsOut: nil
        ) { status, _, image, _, _ in
            if status == noErr { output.image = image }
        }
        guard status == noErr, let image = output.image else {
            reset()
            return nil
        }
        needsKeyframe = false
        return Self.displaySample(image)
    }

    private final class Output: @unchecked Sendable {
        var image: CVImageBuffer?
    }

    private func invalidate() {
        if let session { VTDecompressionSessionInvalidate(session) }
        session = nil
    }

    private func configure(sps: Data, pps: Data) -> Bool {
        reset()
        var description: CMFormatDescription?
        let status = sps.withUnsafeBytes { first in
            pps.withUnsafeBytes { second -> OSStatus in
                guard let a = first.bindMemory(to: UInt8.self).baseAddress,
                      let b = second.bindMemory(to: UInt8.self).baseAddress else { return -1 }
                let pointers = [a, b]
                let sizes = [sps.count, pps.count]
                return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault, parameterSetCount: 2, parameterSetPointers: pointers,
                    parameterSetSizes: sizes, nalUnitHeaderLength: 4, formatDescriptionOut: &description)
            }
        }
        guard status == noErr, let description else { return false }
        let attributes = [kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange] as CFDictionary
        var created: VTDecompressionSession?
        guard VTDecompressionSessionCreate(
            allocator: kCFAllocatorDefault, formatDescription: description, decoderSpecification: nil,
            imageBufferAttributes: attributes, outputCallback: nil, decompressionSessionOut: &created
        ) == noErr, let created else { return false }
        VTSessionSetProperty(created, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        session = created
        format = description
        self.sps = sps
        self.pps = pps
        return true
    }

    private static func compressedSample(_ avcc: Data, format: CMVideoFormatDescription) -> CMSampleBuffer? {
        var block: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault, memoryBlock: nil, blockLength: avcc.count,
            blockAllocator: kCFAllocatorDefault, customBlockSource: nil, offsetToData: 0,
            dataLength: avcc.count, flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block
        ) == noErr, let block else { return nil }
        let copied = avcc.withUnsafeBytes { raw -> OSStatus in
            guard let base = raw.baseAddress else { return -1 }
            return CMBlockBufferReplaceDataBytes(with: base, blockBuffer: block, offsetIntoDestination: 0, dataLength: avcc.count)
        }
        guard copied == noErr else { return nil }
        var sample: CMSampleBuffer?
        var size = avcc.count
        guard CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: format, sampleCount: 1,
            sampleTimingEntryCount: 0, sampleTimingArray: nil, sampleSizeEntryCount: 1,
            sampleSizeArray: &size, sampleBufferOut: &sample
        ) == noErr else { return nil }
        return sample
    }

    private static func displaySample(_ image: CVImageBuffer) -> CMSampleBuffer? {
        var format: CMVideoFormatDescription?
        guard CMVideoFormatDescriptionCreateForImageBuffer(
            allocator: kCFAllocatorDefault, imageBuffer: image, formatDescriptionOut: &format
        ) == noErr, let format else { return nil }
        var timing = CMSampleTimingInfo(duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid)
        var sample: CMSampleBuffer?
        guard CMSampleBufferCreateReadyWithImageBuffer(
            allocator: kCFAllocatorDefault, imageBuffer: image, formatDescription: format,
            sampleTiming: &timing, sampleBufferOut: &sample
        ) == noErr, let sample else { return nil }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
           CFArrayGetCount(attachments) > 0 {
            let first = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                first,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        }
        return sample
    }
}
#endif
