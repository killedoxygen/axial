import CryptoKit
import Foundation
import Security

// Only an Axial release can use this fixed Keychain identity. The release key
// attests the build's one-use code signing certificate, never a path or PID.
let publisher = "N+isR1IVoI3sJJOjvnMWbYekZNLwV0WZfe4cn06qm/4="
func authorized(_ ticket: String) -> Bool {
    let pid = getppid()
    var parent: SecCode?
    var signed: SecStaticCode?
    var info: CFDictionary?
    let attributes = [kSecGuestAttributePid as String: pid] as CFDictionary
    guard pid > 1, SecCodeCopyGuestWithAttributes(nil, attributes, [], &parent) == 0,
          let code = parent,
          SecCodeCopyStaticCode(code, [], &signed) == 0, let executable = signed,
          SecCodeCopySigningInformation(executable, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == 0,
          let fields = info as? [String: Any],
          fields[kSecCodeInfoIdentifier as String] as? String == "com.killedoxygen.axial",
          let flags = fields[kSecCodeInfoFlags as String] as? UInt32, flags & SecCodeSignatureFlags.runtime.rawValue != 0,
          let certs = fields[kSecCodeInfoCertificates as String] as? [SecCertificate],
          let leaf = certs.first, SecCodeCheckValidity(code, [], nil) == 0,
          getppid() == pid else { return false }
    let digest = SHA256.hash(data: SecCertificateCopyData(leaf) as Data).map { String(format: "%02x", $0) }.joined()
    let parts = ticket.split(separator: " ")
    guard parts.count == 3, let time = UInt64(parts[0]), let signature = Data(base64Encoded: String(parts[1])),
          signature.count == 64, let seal = Data(base64Encoded: String(parts[2])),
          let key = try? Curve25519.Signing.PublicKey(rawRepresentation: Data(base64Encoded: publisher)!) else { return false }
    // Minisign authenticates the 64-byte signature followed by its exact trusted comment.
    let comment = "timestamp:\(time)\tfile:axial-mac-\(digest)"
    return key.isValidSignature(seal, for: signature + Data(comment.utf8))
}
func line() -> String? {
    var buffer = [CChar](repeating: 0, count: 256)
    guard fgets(&buffer, 256, stdin) != nil, let end = buffer.firstIndex(of: 10) else { return nil }
    return String(bytes: buffer[..<end].map { UInt8(bitPattern: $0) }, encoding: .utf8)
}

alarm(15)
guard SecKeychainSetUserInteractionAllowed(false) == 0,
      let ticket = line(), authorized(ticket),
      let op = line(), let account = line(), !account.isEmpty, account.utf8.count <= 160 else { exit(1) }
var store: SecKeychain?
guard SecKeychainCopyDomainDefault(.user, &store) == 0, let keychain = store else { exit(1) }
var query: [String: Any] = [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: "com.killedoxygen.axial.credentials.mac",
    kSecAttrAccount as String: account,
    kSecMatchSearchList as String: [keychain]
]
var result: CFTypeRef?
var status: OSStatus
switch op {
case "get":
    query[kSecReturnData as String] = true
    status = SecItemCopyMatching(query as CFDictionary, &result)
    if status == errSecItemNotFound { exit(2) }
    guard status == errSecSuccess, let bytes = result as? Data, bytes.count <= 65536 else { exit(1) }
    FileHandle.standardOutput.write(bytes)
case "set":
    var bytes = Data(count: 65537)
    let n = bytes.withUnsafeMutableBytes { fread($0.baseAddress, 1, 65537, stdin) }
    bytes.count = n
    guard !bytes.isEmpty, bytes.count <= 65536 else { exit(1) }
    var item = query
    item.removeValue(forKey: kSecMatchSearchList as String)
    item[kSecUseKeychain as String] = keychain
    item[kSecValueData as String] = bytes
    status = SecItemAdd(item as CFDictionary, nil)
    if status == errSecDuplicateItem {
        status = SecItemUpdate(query as CFDictionary, [kSecValueData as String: bytes] as CFDictionary)
    }
case "delete":
    status = SecItemDelete(query as CFDictionary)
    if status == errSecItemNotFound { exit(0) }
default: exit(1)
}
exit(status == errSecSuccess ? 0 : 1)
