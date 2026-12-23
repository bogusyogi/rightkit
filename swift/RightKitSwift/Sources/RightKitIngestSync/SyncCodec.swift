// Wire mapping between the payload structs and RightKitCloudSync's transport-neutral `SyncValue`
// fields: same keys, same String/Date/Double field types, inline-vs-asset body rule (text > 200 000
// UTF-8 bytes moves to `textAsset`, `md` to `mdAsset`), tombstone (`deletedAt` set, content cleared).

import Foundation
import RightKitCloudSync

/// One decoded zone record. QueueRequest and Device records ride the same zone
/// change feed as transcripts, so they travel through the engine as items the
/// adapter routes into the Mac-routing ledger instead of the library.
enum SyncItem: Sendable, Equatable {
    case transcript(TranscriptPayload)
    case queueRequest(QueueRequestPayload)
    case device(DevicePayload)

    var itemID: String {
        switch self {
        case .transcript(let value): return value.id
        case .queueRequest(let value): return value.recordName
        case .device(let value): return value.recordName
        }
    }

    var version: Date {
        switch self {
        case .transcript(let value): return value.updatedAt
        case .queueRequest(let value): return value.updatedAt
        case .device(let value): return value.lastSeenAt
        }
    }

    var createdAt: Date {
        switch self {
        case .transcript(let value): return value.createdAt
        case .queueRequest(let value): return value.createdAt
        case .device(let value): return value.lastSeenAt
        }
    }
}

enum IngestSyncCodec {
    /// Keys cleared on a transcript tombstone (identical to the pre-RightKit set).
    static let tombstoneClearedKeys = [
        "title", "text", "textAsset", "md", "mdAsset", "timedJSON", "source",
        "kind", "durationSeconds", "requestID",
    ]

    // MARK: Encode

    static func fields(for payload: TranscriptPayload) -> [String: SyncValue] {
        var fields: [String: SyncValue] = [
            "id": .string(payload.id),
            "title": optional(payload.title),
            "source": .string(payload.source),
            "kind": optional(payload.kind),
            "durationSeconds": payload.durationSeconds.map(SyncValue.double) ?? .null,
            "createdAt": .date(payload.createdAt),
            "updatedAt": .date(payload.updatedAt),
            "deletedAt": .null,
            "originDeviceID": .string(payload.originDeviceID),
            "requestID": optional(payload.requestID),
            "timedJSON": optional(payload.timedJSON),
        ]
        fields.merge(bodyFields(for: payload)) { _, body in body }
        return fields
    }

    /// The text / markdown body fields: inline up to 200 000 UTF-8 bytes, otherwise an asset.
    static func bodyFields(for payload: TranscriptPayload) -> [String: SyncValue] {
        var fields: [String: SyncValue] = [:]
        body(payload.text, inline: "text", asset: "textAsset", into: &fields)
        if let markdown = payload.markdown {
            body(markdown, inline: "md", asset: "mdAsset", into: &fields)
        } else {
            fields["md"] = .null
            fields["mdAsset"] = .null
        }
        return fields
    }

    static func fields(for request: QueueRequestPayload) -> [String: SyncValue] {
        [
            "id": .string(request.id),
            "url": .string(request.url),
            "mode": .string(request.mode.rawValue),
            "quality": optional(request.quality),
            "createdAt": .date(request.createdAt),
            "requestingDevice": .string(request.requestingDevice),
            "status": .string(request.status.rawValue),
            "statusDetail": optional(request.statusDetail),
            "itemID": optional(request.itemID),
            "executingDevice": optional(request.executingDevice),
            "updatedAt": .date(request.updatedAt),
        ]
    }

    static func fields(for device: DevicePayload) -> [String: SyncValue] {
        [
            "id": .string(device.id),
            "name": .string(device.name),
            "platform": .string(device.platform.rawValue),
            "lastSeenAt": .date(device.lastSeenAt),
        ]
    }

    static func tombstoneFields(itemID: String, deletedAt: Date) -> [String: SyncValue] {
        SyncTombstone.fields(itemID: itemID, deletedAt: deletedAt, clearing: tombstoneClearedKeys)
    }

    // MARK: Decode

    /// Throws for a record that is not a well-formed Transcript / QueueRequest /
    /// Device; the engine quarantines it (counted, never fatal).
    static func decode(_ record: SyncRecord) throws -> SyncRemoteChange<SyncItem> {
        switch record.recordType {
        case IngestCloud.RecordType.transcript:
            let f = record.fields
            if let deletedAt = f["deletedAt"]?.dateValue {
                return .tombstone(itemID: f["id"]?.stringValue ?? record.recordName, version: deletedAt)
            }
            guard let id = f["id"]?.stringValue,
                  let text = bodyString(f["text"], f["textAsset"]),
                  let source = f["source"]?.stringValue
            else { throw CloudSyncError.malformedRecord(record.recordName) }
            let created = f["createdAt"]?.dateValue ?? record.createdAt ?? Date()
            return .upsert(.transcript(TranscriptPayload(
                id: id,
                title: f["title"]?.stringValue,
                text: text,
                markdown: bodyString(f["md"], f["mdAsset"]),
                timedJSON: f["timedJSON"]?.stringValue,
                source: source,
                kind: f["kind"]?.stringValue,
                durationSeconds: f["durationSeconds"]?.doubleValue ?? f["durationSeconds"]?.intValue.map(Double.init),
                createdAt: created,
                updatedAt: f["updatedAt"]?.dateValue ?? record.modifiedAt ?? created,
                originDeviceID: f["originDeviceID"]?.stringValue ?? "unknown",
                requestID: f["requestID"]?.stringValue
            )))

        case IngestCloud.RecordType.queueRequest:
            let f = record.fields
            guard let id = f["id"]?.stringValue,
                  let url = f["url"]?.stringValue,
                  let mode = f["mode"]?.stringValue.flatMap(QueueRequestMode.init(rawValue:)),
                  let status = f["status"]?.stringValue.flatMap(QueueRequestStatus.init(rawValue:)),
                  let device = f["requestingDevice"]?.stringValue
            else { throw CloudSyncError.malformedRecord(record.recordName) }
            let created = f["createdAt"]?.dateValue ?? record.createdAt ?? Date()
            return .upsert(.queueRequest(QueueRequestPayload(
                id: id, url: url, mode: mode, quality: f["quality"]?.stringValue,
                createdAt: created, requestingDevice: device, status: status,
                statusDetail: f["statusDetail"]?.stringValue, itemID: f["itemID"]?.stringValue,
                executingDevice: f["executingDevice"]?.stringValue,
                updatedAt: f["updatedAt"]?.dateValue ?? record.modifiedAt ?? created
            )))

        case IngestCloud.RecordType.device:
            let f = record.fields
            guard let id = f["id"]?.stringValue,
                  let name = f["name"]?.stringValue,
                  let platform = f["platform"]?.stringValue.flatMap(DevicePayload.Platform.init(rawValue:))
            else { throw CloudSyncError.malformedRecord(record.recordName) }
            return .upsert(.device(DevicePayload(
                id: id, name: name, platform: platform,
                lastSeenAt: f["lastSeenAt"]?.dateValue ?? record.modifiedAt ?? Date()
            )))

        default:
            throw CloudSyncError.malformedRecord(record.recordName)
        }
    }

    // MARK: Helpers

    private static func optional(_ value: String?) -> SyncValue { value.map(SyncValue.string) ?? .null }

    private static func body(_ value: String, inline: String, asset: String, into fields: inout [String: SyncValue]) {
        if value.utf8.count <= IngestCloud.inlineTextLimitBytes {
            fields[inline] = .string(value)
            fields[asset] = .null
        } else {
            fields[asset] = .asset(Data(value.utf8))
            fields[inline] = .null
        }
    }

    private static func bodyString(_ inline: SyncValue?, _ asset: SyncValue?) -> String? {
        if let value = inline?.stringValue { return value }
        if let data = asset?.dataValue { return String(data: data, encoding: .utf8) }
        return nil
    }
}
