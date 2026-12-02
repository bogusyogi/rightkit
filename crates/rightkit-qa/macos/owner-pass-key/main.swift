import CryptoKit
import Foundation

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

func hex(_ data: Data) -> String {
    data.map { String(format: "%02x", $0) }.joined()
}

func load(_ path: String) -> SecureEnclave.P256.Signing.PrivateKey {
    guard let handle = FileManager.default.contents(atPath: path) else { fail("no key handle at \(path)") }
    do {
        return try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: handle)
    } catch {
        fail("this computer's Secure Enclave does not accept the key handle at \(path): \(error)")
    }
}

func sign(_ key: SecureEnclave.P256.Signing.PrivateKey, _ message: Data) -> Data {
    do {
        return try key.signature(for: message).rawRepresentation
    } catch {
        fail("sign: \(error)")
    }
}

let arguments = CommandLine.arguments
guard arguments.count >= 3 else {
    fail("usage: owner-pass-key make <handle-file> | public <handle-file> | sign <handle-file> <file> <signature-out> | check <handle-file>")
}
let handlePath = arguments[2]
switch arguments[1] {
case "make":
    guard SecureEnclave.isAvailable else { fail("this computer has no Secure Enclave") }
    if FileManager.default.fileExists(atPath: handlePath) { fail("a key handle already exists at \(handlePath); it is not replaced") }
    let key: SecureEnclave.P256.Signing.PrivateKey
    do {
        key = try SecureEnclave.P256.Signing.PrivateKey()
    } catch {
        fail("make: \(error)")
    }
    guard FileManager.default.createFile(
        atPath: handlePath, contents: key.dataRepresentation, attributes: [.posixPermissions: 0o600])
    else { fail("cannot write \(handlePath)") }
    print(hex(key.publicKey.x963Representation))
case "public":
    print(hex(load(handlePath).publicKey.x963Representation))
case "sign":
    guard arguments.count == 5 else { fail("usage: owner-pass-key sign <handle-file> <file> <signature-out>") }
    guard let message = FileManager.default.contents(atPath: arguments[3]) else { fail("cannot read \(arguments[3])") }
    let signature = sign(load(handlePath), message)
    guard FileManager.default.createFile(atPath: arguments[4], contents: signature) else { fail("cannot write \(arguments[4])") }
    print("signed \(message.count) bytes, signature \(signature.count) bytes")
case "check":
    let key = load(handlePath)
    let message = "rightkit owner-pass self-check".data(using: .utf8)!
    let signature = sign(key, message)
    guard let parsed = try? P256.Signing.ECDSASignature(rawRepresentation: signature) else { fail("signature is not 64 bytes") }
    guard key.publicKey.isValidSignature(parsed, for: message) else { fail("the signature does not verify") }
    print("sign and verify ok; public key \(key.publicKey.x963Representation.count) bytes, signature \(signature.count) bytes")
default:
    fail("unknown command \(arguments[1])")
}
