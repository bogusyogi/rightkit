#if os(macOS)
import CoreMedia
import Foundation
import VideoToolbox

/// One hardware H.264 session: real time, no frame reordering. Confined to its owner's queue.
final class RightKitRemoteDesktopEncoder {
    enum Output: Sendable {
        case accessUnit(Data, isKeyframe: Bool)
        case dropped
        case failed(OSStatus)
    }

    let width: Int
    let height: Int
    private var session: VTCompressionSession?

    init(width: Int, height: Int, framesPerSecond: Int, bitsPerSecond: Int) throws {
        self.width = width
        self.height = height
        var created: VTCompressionSession?
        var status: OSStatus = noErr
        // Low-latency rate control first; some hardware only offers the ordinary hardware encoder.
        for lowLatency in [true, false] {
            var specification: [CFString: Any] = [
                kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: true,
            ]
            if lowLatency { specification[kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = true }
            status = VTCompressionSessionCreate(
                allocator: nil, width: Int32(width), height: Int32(height), codecType: kCMVideoCodecType_H264,
                encoderSpecification: specification as CFDictionary, imageBufferAttributes: nil,
                compressedDataAllocator: nil, outputCallback: nil, refcon: nil, compressionSessionOut: &created)
            if status == noErr, created != nil { break }
        }
        guard status == noErr, let created else { throw RightKitRemoteDesktopError.encoderUnavailable(status) }
        session = created
        VTSessionSetProperty(created, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(created, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(created, key: kVTCompressionPropertyKey_ProfileLevel, value: kVTProfileLevel_H264_High_AutoLevel)
        VTSessionSetProperty(created, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: framesPerSecond as CFNumber)
        VTSessionSetProperty(created, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: (framesPerSecond * 10) as CFNumber)
        setBitrate(bitsPerSecond)
        VTCompressionSessionPrepareToEncodeFrames(created)
    }

    deinit { invalidate() }

    func setBitrate(_ bitsPerSecond: Int) {
        guard let session else { return }
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: bitsPerSecond as CFNumber)
    }

    /// `output` runs once, on a VideoToolbox thread, when this returns `noErr`.
    func encode(
        _ image: CVPixelBuffer, at time: CMTime, forceKeyframe: Bool,
        output: @escaping @Sendable (Output) -> Void
    ) -> OSStatus {
        guard let session else { return kVTInvalidSessionErr }
        let properties: CFDictionary? = forceKeyframe
            ? [kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary
            : nil
        return VTCompressionSessionEncodeFrame(
            session, imageBuffer: image, presentationTimeStamp: time, duration: .invalid,
            frameProperties: properties, infoFlagsOut: nil
        ) { status, _, sample in
            guard status == noErr else { return output(.failed(status)) }
            guard let sample else { return output(.dropped) }
            output(Self.accessUnit(from: sample))
        }
    }

    /// Flushes pending frames and frees the hardware session.
    func invalidate() {
        guard let session else { return }
        self.session = nil
        VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
        VTCompressionSessionInvalidate(session)
    }

    private static func accessUnit(from sample: CMSampleBuffer) -> Output {
        let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[CFString: Any]]
        let isKeyframe = !(attachments?.first?[kCMSampleAttachmentKey_NotSync] as? Bool ?? false)
        guard let format = CMSampleBufferGetFormatDescription(sample),
              let block = CMSampleBufferGetDataBuffer(sample) else { return .dropped }

        var parameterSets: [[UInt8]] = []
        var count = 0
        var lengthSize: Int32 = 0
        var status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            format, parameterSetIndex: 0, parameterSetPointerOut: nil, parameterSetSizeOut: nil,
            parameterSetCountOut: &count, nalUnitHeaderLengthOut: &lengthSize)
        guard status == noErr else { return .failed(status) }
        if isKeyframe {
            for index in 0..<count {
                var pointer: UnsafePointer<UInt8>?
                var size = 0
                status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    format, parameterSetIndex: index, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
                    parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil)
                guard status == noErr, let pointer else { return .failed(status) }
                parameterSets.append(Array(UnsafeBufferPointer(start: pointer, count: size)))
            }
        }

        let length = CMBlockBufferGetDataLength(block)
        guard length > 0 else { return .dropped }
        var avcc = [UInt8](repeating: 0, count: length)
        status = avcc.withUnsafeMutableBytes { bytes in
            guard let base = bytes.baseAddress else { return kCMBlockBufferBadPointerParameterErr }
            return CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: base)
        }
        guard status == noErr else { return .failed(status) }
        guard let data = RightKitRemoteDesktopRules.annexB(
            avcc: avcc, lengthSize: Int(lengthSize), parameterSets: parameterSets)
        else { return .failed(kCMBlockBufferBadLengthParameterErr) }
        return .accessUnit(data, isKeyframe: isKeyframe)
    }
}
#endif
