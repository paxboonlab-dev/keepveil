import Foundation
import Network
import XCTest
@testable import Keepveil

@MainActor
final class KeepveilTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        Prefs().clear()
        Prefs().resetReviewPrompt()
        try? FileManager.default.removeItem(at: Prefs.cacheDirectory.appendingPathComponent("vault.kdbx"))
    }

    override func tearDown() async throws {
        Prefs().clear()
        Prefs().resetReviewPrompt()
        try? FileManager.default.removeItem(at: Prefs.cacheDirectory.appendingPathComponent("vault.kdbx"))
        try await super.tearDown()
    }

    func testLocalVaultLifecycle() async throws {
        let store = VaultStore(canSync: true, publishesIdentities: false)
        XCTAssertFalse(store.isUnlocked)
        if case .notConfigured = store.state {} else {
            XCTFail("Expected notConfigured initial state")
        }

        try await store.createLocalVault(name: "Test Mobile", masterPassword: "correct-horse-battery")
        XCTAssertTrue(store.isUnlocked)
        XCTAssertEqual(store.vault?.name(), "Test Mobile")
        XCTAssertEqual(store.prefs.source, .local(name: "Test Mobile.kdbx"))
        XCTAssertFalse(store.prefs.pendingUpload)

        let cacheUrl = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        XCTAssertTrue(FileManager.default.fileExists(atPath: cacheUrl.path))
        let values = try cacheUrl.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(values.isExcludedFromBackup, true)

        store.lock()
        XCTAssertFalse(store.isUnlocked)

        do {
            try await store.unlock(masterPassword: "wrong-password")
            XCTFail("Expected unlock to fail with wrong password")
        } catch {
            XCTAssertEqual(error.vaultMessage, L("err_wrong_password"))
        }

        try await store.unlock(masterPassword: "correct-horse-battery")
        XCTAssertTrue(store.isUnlocked)
        await store.syncNow()
        XCTAssertEqual(store.sync, .idle)
        XCTAssertFalse(store.prefs.pendingUpload)

        store.signOut()
        XCTAssertFalse(store.isUnlocked)
        XCTAssertNil(store.prefs.source)
        XCTAssertFalse(FileManager.default.fileExists(atPath: cacheUrl.path))
    }

    func testCrudTotpGeneratorAndTrash() async throws {
        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.createLocalVault(name: "CRUD Vault", masterPassword: "master-pw")
        let vault = try XCTUnwrap(store.vault)

        let generated = try generatePassword(length: 28, upper: true, lower: true, digits: true, symbols: true)
        XCTAssertEqual(generated.count, 28)

        let input = ItemInput(
            id: nil,
            title: "GitHub",
            username: "octocat",
            password: generated,
            urls: ["github.com", "https://api.example.com", "   "],
            notes: "Work account",
            favorite: true,
            totp: "JBSWY3DPEHPK3PXP"
        )
        let id = try await store.saveItem(input)
        let saved = try XCTUnwrap(vault.item(id: id))
        XCTAssertEqual(saved.title, "GitHub")
        XCTAssertEqual(saved.username, "octocat")
        XCTAssertEqual(saved.urls, ["github.com", "https://api.example.com"])
        XCTAssertTrue(saved.favorite)
        XCTAssertTrue(saved.hasTotp)

        let totp = try XCTUnwrap(try vault.totp(id: id))
        XCTAssertEqual(totp.code.count, 6)
        XCTAssertEqual(totp.period, 30)
        XCTAssertTrue((1...30).contains(totp.remaining))

        // Invalid TOTP is rejected
        let badTotp = ItemInput(
            id: id, title: "GitHub", username: "octocat", password: generated,
            urls: ["github.com"], notes: "", favorite: true, totp: "not valid !!!"
        )
        do {
            _ = try await store.saveItem(badTotp)
            XCTFail("Expected invalid-totp error")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "invalid-totp")
        }

        // Remove TOTP
        let removeTotp = ItemInput(
            id: id, title: "GitHub", username: "octocat", password: generated,
            urls: ["github.com"], notes: "", favorite: false, totp: ""
        )
        _ = try await store.saveItem(removeTotp)
        XCTAssertFalse(try XCTUnwrap(vault.item(id: id)).hasTotp)
        XCTAssertFalse(try XCTUnwrap(vault.item(id: id)).favorite)

        // Trash removes from active items
        try await store.trashItem(id)
        XCTAssertNil(vault.item(id: id))
    }

    func testFileTwoWaySyncMerge() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-sync-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let fileURL = dir.appendingPathComponent("Shared.kdbx")
        let initialVault = try createVault(name: "Shared", password: "pw")
        let initialBytes = try initialVault.serialize()
        try VaultFile.write(initialBytes, to: fileURL)

        let vaultA = try openVault(bytes: try VaultFile.read(fileURL), password: "pw")
        let vaultB = try openVault(bytes: try VaultFile.read(fileURL), password: "pw")

        _ = try vaultA.saveItem(input: ItemInput(
            id: nil, title: "From A", username: "a", password: "pa",
            urls: ["https://a.example"], notes: "", favorite: false, totp: nil
        ))
        _ = try vaultB.saveItem(input: ItemInput(
            id: nil, title: "From B", username: "b", password: "pb",
            urls: ["https://b.example"], notes: "", favorite: false, totp: nil
        ))

        try VaultFile.write(try vaultB.serialize(), to: fileURL)
        let bookmark = try fileURL.bookmarkData()
        let outcome = try VaultFile.sync(vaultA, bookmark: bookmark)
        XCTAssertTrue(outcome.changedLocally)
        XCTAssertEqual(Set(vaultA.items().map(\.title)), ["From A", "From B"])

        let onDisk = try openVault(bytes: try VaultFile.read(fileURL), password: "pw")
        XCTAssertEqual(Set(onDisk.items().map(\.title)), ["From A", "From B"])
    }

    func testWebDavEndToEndSync() async throws {
        let seedVault = try createVault(name: "DAV Vault", password: "pw")
        let seedBytes = try seedVault.serialize()
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        server.seed(path: "/Keepveil/Keepveil.kdbx", data: seedBytes)

        let baseURL = "http://127.0.0.1:\(port)/dav/"
        let config = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/Keepveil.kdbx")

        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.setUpWebDav(config, masterPassword: "pw")
        XCTAssertTrue(store.isUnlocked)
        let firstEtag = store.prefs.etag
        XCTAssertNotNil(firstEtag)

        // Edit locally and sync -> PUT updates ETag
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Synced Item", username: "u", password: "p",
            urls: ["https://sync.example"], notes: "", favorite: false, totp: nil
        ))
        await store.syncNow()
        XCTAssertEqual(store.sync, .idle)
        XCTAssertFalse(store.prefs.pendingUpload)
        XCTAssertNotEqual(store.prefs.etag, firstEtag)

        // Second sync with unchanged server -> 304 Not Modified
        let etagAfterPut = store.prefs.etag
        await store.syncNow()
        XCTAssertEqual(store.sync, .idle)
        XCTAssertEqual(store.prefs.etag, etagAfterPut)
        XCTAssertTrue(server.sawNotModified)

        // Wrong WebDAV password -> err_webdav_auth
        let badConfig = WebDavConfig(url: baseURL, username: "alice", password: "wrong", remotePath: "/Keepveil/Keepveil.kdbx")
        do {
            _ = try await offMain { try webdavFetch(config: badConfig) }
            XCTFail("Expected webdav-auth error")
        } catch {
            XCTAssertEqual(error.vaultMessage, L("err_webdav_auth"))
        }
    }

    func testKeychainClipboardThemeAndPrivacyManifest() throws {
        // Keychain round-trip (uses fallback when unsigned app-group entitlement is absent).
        try Keychain.set(Data("s3cr3t-dav".utf8), .webdavPassword)
        let readBack = try Keychain.get(.webdavPassword)
        XCTAssertEqual(String(data: readBack, encoding: .utf8), "s3cr3t-dav")
        Keychain.delete(.webdavPassword)

        // Clipboard secret copy should not throw and sets pasteboard text.
        Clipboard.copy("temp-secret-123", secret: true)
        XCTAssertEqual(UIPasteboard.general.string, "temp-secret-123")

        // Theme helpers handle `api` item kind cleanly.
        XCTAssertEqual(kindIcon("api"), "terminal")
        XCTAssertNotEqual(kindLabel("api"), kindLabel("login"))

        // PrivacyInfo.xcprivacy must exist in both main app and AutoFill extension bundles.
        XCTAssertNotNil(Bundle.main.url(forResource: "PrivacyInfo", withExtension: "xcprivacy"))
        let autoFillManifest = Bundle.main.bundleURL
            .appendingPathComponent("PlugIns/KeepveilAutoFill.appex/PrivacyInfo.xcprivacy")
        XCTAssertTrue(FileManager.default.fileExists(atPath: autoFillManifest.path))
    }

    func testManualLockSuppressesAutoBiometric() async throws {
        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.createLocalVault(name: "Bio Lock Test", masterPassword: "master-pw")

        store.lock()
        XCTAssertFalse(store.suppressAutoBiometric)
        XCTAssertFalse(store.consumeSuppressAutoBiometric())

        try await store.unlock(masterPassword: "master-pw")
        store.lock(manual: true)
        XCTAssertTrue(store.suppressAutoBiometric)
        XCTAssertTrue(store.consumeSuppressAutoBiometric())
        XCTAssertFalse(store.consumeSuppressAutoBiometric())

        try await store.unlock(masterPassword: "master-pw")
        XCTAssertFalse(store.suppressAutoBiometric)
    }

    func testSwitchToExportedFileMigratesFromLocalAndWebDav() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-export-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.createLocalVault(name: "Export Vault", masterPassword: "pw")
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Initial", username: "u1", password: "p1",
            urls: ["https://initial.example"], notes: "", favorite: false, totp: nil
        ))

        let localExportURL = dir.appendingPathComponent("Exported.kdbx")
        let exportedBytes = try await store.serializeCurrentVault()
        try VaultFile.write(exportedBytes, to: localExportURL)
        try await store.switchToExportedFile(localExportURL)

        if case let .file(_, name) = store.prefs.source {
            XCTAssertEqual(name, "Exported.kdbx")
        } else {
            XCTFail("Expected .file source after switchToExportedFile")
        }
        XCTAssertNil(store.prefs.etag)
        XCTAssertFalse(store.prefs.pendingUpload)
        XCTAssertEqual(store.sync, .idle)

        _ = try await store.saveItem(ItemInput(
            id: nil, title: "After Export", username: "u2", password: "p2",
            urls: ["https://after.example"], notes: "", favorite: false, totp: nil
        ))
        await store.syncNow()
        XCTAssertEqual(store.sync, .idle)
        let onDisk = try openVault(bytes: try VaultFile.read(localExportURL), password: "pw")
        XCTAssertEqual(Set(onDisk.items().map(\.title)), ["Initial", "After Export"])

        // Wrong master password rejected when enabling biometrics.
        do {
            try await store.enableBiometric(masterPassword: "wrong")
            XCTFail("Expected enableBiometric to fail with wrong password")
        } catch {
            XCTAssertEqual(error.vaultMessage, L("err_wrong_password"))
        }
        XCTAssertFalse(store.prefs.biometricEnabled)

        // Also verify migrating from WebDAV clears etag and stored WebDAV password.
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        server.seed(path: "/Keepveil/Keepveil.kdbx", data: try VaultFile.read(localExportURL))
        let config = WebDavConfig(url: "http://127.0.0.1:\(port)/dav/", username: "alice", password: "app-secret", remotePath: "/Keepveil/Keepveil.kdbx")
        try await store.setUpWebDav(config, masterPassword: "pw")
        XCTAssertNotNil(store.prefs.etag)
        XCTAssertNoThrow(try Keychain.get(.webdavPassword))

        let davExportURL = dir.appendingPathComponent("MigratedFromDav.kdbx")
        try VaultFile.write(try await store.serializeCurrentVault(), to: davExportURL)
        try await store.switchToExportedFile(davExportURL)
        if case let .file(_, name) = store.prefs.source {
            XCTAssertEqual(name, "MigratedFromDav.kdbx")
        } else {
            XCTFail("Expected .file source after migrating from WebDAV")
        }
        XCTAssertNil(store.prefs.etag)
        XCTAssertFalse(store.prefs.pendingUpload)
        XCTAssertThrowsError(try Keychain.get(.webdavPassword))
    }

    func testReviewPromptPolicyAndGating() {
        XCTAssertTrue(ReviewPrompt.appStoreReviewURL.absoluteString.contains("id6850547500"))
        XCTAssertTrue(ReviewPrompt.appStoreReviewURL.absoluteString.contains("action=write-review"))

        let store = VaultStore(canSync: true, publishesIdentities: false)
        let t0 = Date(timeIntervalSince1970: 1_760_000_000)

        // Extension mode never records actions or prompts.
        let extStore = VaultStore(canSync: false, publishesIdentities: false)
        extStore.recordPositiveAction(now: t0, currentVersion: "1.0.1")
        XCTAssertEqual(extStore.prefs.positiveActionCount, 0)
        XCTAssertEqual(extStore.reviewPromptNonce, 0)

        // Same-day actions (even 3+) do not trigger a prompt.
        store.recordPositiveAction(now: t0, currentVersion: "1.0.1")
        store.recordPositiveAction(now: t0.addingTimeInterval(60), currentVersion: "1.0.1")
        store.recordPositiveAction(now: t0.addingTimeInterval(120), currentVersion: "1.0.1")
        XCTAssertEqual(store.prefs.positiveActionCount, 3)
        XCTAssertEqual(store.reviewPromptNonce, 0)

        // After >= 2 days and >= 3 actions, prompts once.
        let tDay3 = t0.addingTimeInterval(2 * 24 * 60 * 60 + 60)
        store.recordPositiveAction(now: tDay3, currentVersion: "1.0.1")
        XCTAssertEqual(store.reviewPromptNonce, 1)

        // Same version never re-triggers, even after cooldown.
        let tDay60 = tDay3.addingTimeInterval(60 * 24 * 60 * 60)
        store.recordPositiveAction(now: tDay60, currentVersion: "1.0.1")
        XCTAssertEqual(store.reviewPromptNonce, 1)

        // Newer version within 45-day cooldown still does not trigger.
        let tDay20 = tDay3.addingTimeInterval(20 * 24 * 60 * 60)
        store.recordPositiveAction(now: tDay20, currentVersion: "1.0.2")
        XCTAssertEqual(store.reviewPromptNonce, 1)

        // Newer version after >= 45 days triggers again.
        let tDay50 = tDay3.addingTimeInterval(45 * 24 * 60 * 60 + 60)
        store.recordPositiveAction(now: tDay50, currentVersion: "1.0.2")
        XCTAssertEqual(store.reviewPromptNonce, 2)
    }
}

/// Minimal in-process HTTP/1.1 WebDAV mock server using Network.framework (`127.0.0.1:0`).
private final class MockWebDavServer: @unchecked Sendable {
    private let queue = DispatchQueue(label: "mock-webdav")
    private let listener: NWListener
    private let expectedAuth: String
    private var files: [String: (data: Data, etag: String)] = [:]
    private var nextTag = 1
    private(set) var sawNotModified = false

    init(expectedUser: String, expectedPass: String) throws {
        let token = Data("\(expectedUser):\(expectedPass)".utf8).base64EncodedString()
        expectedAuth = "Basic \(token)"
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = NWEndpoint.hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: params)
    }

    func seed(path: String, data: Data) {
        queue.sync {
            files[path] = (data, "\"\(nextTag)\"")
            nextTag += 1
        }
    }

    func start() async throws -> UInt16 {
        try await withCheckedThrowingContinuation { cont in
            var resumed = false
            listener.stateUpdateHandler = { [weak self] state in
                guard !resumed else { return }
                switch state {
                case .ready:
                    resumed = true
                    if let port = self?.listener.port?.rawValue {
                        cont.resume(returning: port)
                    } else {
                        cont.resume(throwing: URLError(.cannotFindHost))
                    }
                case let .failed(error):
                    resumed = true
                    cont.resume(throwing: error)
                default:
                    break
                }
            }
            listener.newConnectionHandler = { [weak self] conn in
                self?.handle(conn)
            }
            listener.start(queue: queue)
        }
    }

    func stop() {
        listener.cancel()
    }

    private func handle(_ conn: NWConnection) {
        conn.start(queue: queue)
        receiveRequest(conn, buffer: Data())
    }

    private func receiveRequest(_ conn: NWConnection, buffer: Data) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] chunk, _, isComplete, _ in
            guard let self else { conn.cancel(); return }
            var buf = buffer
            if let chunk { buf.append(chunk) }
            if let sep = buf.range(of: Data("\r\n\r\n".utf8)) {
                let headerData = buf[..<sep.lowerBound]
                let headerStr = String(decoding: headerData, as: UTF8.self)
                let lines = headerStr.components(separatedBy: "\r\n")
                var contentLength = 0
                var headers: [String: String] = [:]
                for line in lines.dropFirst() {
                    if let idx = line.firstIndex(of: ":") {
                        let k = line[..<idx].trimmingCharacters(in: .whitespaces).lowercased()
                        let v = line[line.index(after: idx)...].trimmingCharacters(in: .whitespaces)
                        headers[k] = v
                        if k == "content-length" { contentLength = Int(v) ?? 0 }
                    }
                }
                let bodyStart = sep.upperBound
                if buf.count >= bodyStart + contentLength {
                    let body = buf.subdata(in: bodyStart..<(bodyStart + contentLength))
                    let reqLine = lines.first?.split(separator: " ") ?? []
                    let method = reqLine.first.map(String.init) ?? "GET"
                    let rawPath = reqLine.count > 1 ? String(reqLine[1]) : "/"
                    let response = self.respond(method: method, rawPath: rawPath, headers: headers, body: body)
                    conn.send(content: response, completion: .contentProcessed { _ in
                        conn.cancel()
                    })
                    return
                }
            }
            if isComplete { conn.cancel(); return }
            self.receiveRequest(conn, buffer: buf)
        }
    }

    private func respond(method: String, rawPath: String, headers: [String: String], body: Data) -> Data {
        if headers["authorization"] != expectedAuth {
            return httpResponse(status: "401 Unauthorized", etag: nil, body: Data())
        }
        let path = rawPath.hasPrefix("/dav") ? String(rawPath.dropFirst(4)) : rawPath
        switch method {
        case "MKCOL", "PROPFIND":
            return httpResponse(status: method == "MKCOL" ? "201 Created" : "207 Multi-Status", etag: nil, body: Data())
        case "HEAD":
            guard let entry = files[path] else {
                return httpResponse(status: "404 Not Found", etag: nil, body: Data())
            }
            return httpResponse(status: "200 OK", etag: entry.etag, body: Data())
        case "GET":
            guard let entry = files[path] else {
                return httpResponse(status: "404 Not Found", etag: nil, body: Data())
            }
            if headers["if-none-match"] == entry.etag {
                sawNotModified = true
                return httpResponse(status: "304 Not Modified", etag: entry.etag, body: Data())
            }
            return httpResponse(status: "200 OK", etag: entry.etag, body: entry.data)
        case "PUT":
            let current = files[path]?.etag
            if let want = headers["if-match"], want != current {
                return httpResponse(status: "412 Precondition Failed", etag: nil, body: Data())
            }
            let tag = "\"\(nextTag)\""
            nextTag += 1
            files[path] = (body, tag)
            return httpResponse(status: "201 Created", etag: tag, body: Data())
        default:
            return httpResponse(status: "405 Method Not Allowed", etag: nil, body: Data())
        }
    }

    private func httpResponse(status: String, etag: String?, body: Data) -> Data {
        var head = "HTTP/1.1 \(status)\r\n"
        if let etag { head += "ETag: \(etag)\r\n" }
        head += "Content-Length: \(body.count)\r\nConnection: close\r\n\r\n"
        var out = Data(head.utf8)
        out.append(body)
        return out
    }
}
