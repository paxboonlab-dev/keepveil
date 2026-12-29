import Foundation
import Network
import StoreKit
import StoreKitTest
import XCTest
@testable import Keepveil

@MainActor
final class KeepveilTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        Prefs().clear()
        Prefs().resetReviewPrompt()
        Prefs().resetProForTesting()
        try? FileManager.default.removeItem(at: Prefs.cacheDirectory.appendingPathComponent("vault.kdbx"))
    }

    override func tearDown() async throws {
        Prefs().clear()
        Prefs().resetReviewPrompt()
        Prefs().resetProForTesting()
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
        XCTAssertEqual(values.isExcludedFromBackup, false)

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

        // Trash moves to trashedItems, restore returns to active items, purge removes permanently.
        try await store.trashItem(id)
        XCTAssertNil(vault.item(id: id))
        XCTAssertEqual(vault.trashedItems().map(\.id), [id])

        try await store.restoreItem(id)
        XCTAssertNotNil(vault.item(id: id))
        XCTAssertTrue(vault.trashedItems().isEmpty)

        try await store.trashItem(id)
        XCTAssertEqual(vault.trashedItems().map(\.id), [id])
        try await store.purgeItem(id)
        XCTAssertNil(vault.item(id: id))
        XCTAssertTrue(vault.trashedItems().isEmpty)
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
        store.prefs.proUnlocked = true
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
        let exportedCacheValues = try Prefs.cacheDirectory.appendingPathComponent("vault.kdbx").resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(exportedCacheValues.isExcludedFromBackup, true)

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

    func testLegacyPaidVersionDetection() {
        XCTAssertTrue(ProProduct.isLegacyPaidVersion("1"))
        XCTAssertTrue(ProProduct.isLegacyPaidVersion("2"))
        XCTAssertTrue(ProProduct.isLegacyPaidVersion(" 1 "))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion("0"))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion("3"))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion("10"))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion("1.0"))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion("1.0.0"))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion(""))
        XCTAssertFalse(ProProduct.isLegacyPaidVersion(nil))
    }

    func testProEntitlementSurvivesSignOutClear() {
        let prefs = Prefs()
        prefs.resetProForTesting()
        XCTAssertFalse(prefs.proUnlocked)
        XCTAssertNil(prefs.proSource)

        prefs.proUnlocked = true
        prefs.proSource = "legacy"
        prefs.legacyAppTransactionChecked = true
        prefs.clear()

        XCTAssertTrue(prefs.proUnlocked)
        XCTAssertEqual(prefs.proSource, "legacy")
        XCTAssertTrue(prefs.legacyAppTransactionChecked)

        prefs.resetProForTesting()
        XCTAssertFalse(prefs.proUnlocked)
        XCTAssertNil(prefs.proSource)
        XCTAssertFalse(prefs.legacyAppTransactionChecked)
    }

    func testDebugOverrideAndEntitlementTransitions() {
        let prefs = Prefs()
        prefs.resetProForTesting()
        defer { prefs.resetProForTesting() }

        let store = EntitlementStore(prefs: prefs, listenToTransactions: false)
        var observed: [Bool] = []
        store.onProStateChanged = { observed.append($0) }

        XCTAssertFalse(store.isPro)
        XCTAssertFalse(store.isLegacyBuyer)

        // Legacy buyer unlocks Pro without revoking offline later.
        store.applyEntitlement(hasIAP: false, hasLegacy: true, appTransactionVerified: true)
        XCTAssertTrue(store.isPro)
        XCTAssertTrue(store.isLegacyBuyer)
        XCTAssertTrue(prefs.proUnlocked)
        XCTAssertEqual(prefs.proSource, "legacy")

        // Offline failure (appTransactionVerified == false) must not revoke cached Pro.
        store.applyEntitlement(hasIAP: false, hasLegacy: false, appTransactionVerified: false)
        XCTAssertTrue(store.isPro)

        // Verified IAP overrides legacy marker cleanly.
        store.applyEntitlement(hasIAP: true, hasLegacy: true, appTransactionVerified: true)
        XCTAssertTrue(store.isPro)
        XCTAssertFalse(store.isLegacyBuyer)
        XCTAssertEqual(prefs.proSource, "iap")

        // Missing IAP entitlement revokes an IAP-sourced unlock even without AppTransaction.
        store.applyEntitlement(hasIAP: false, hasLegacy: false, appTransactionVerified: false)
        XCTAssertFalse(store.isPro)
        XCTAssertFalse(prefs.proUnlocked)
        XCTAssertNil(prefs.proSource)

        // Legacy unlock is restored and revoked only when AppTransaction verifies no legacy build.
        store.applyEntitlement(hasIAP: false, hasLegacy: true, appTransactionVerified: true)
        XCTAssertTrue(store.isPro)
        store.applyEntitlement(hasIAP: false, hasLegacy: false, appTransactionVerified: true)
        XCTAssertFalse(store.isPro)
        XCTAssertFalse(prefs.proUnlocked)
        XCTAssertEqual(observed, [true, false, true, false])
    }

    func testWebDavSyncPausedAfterProRevocationAndResumes() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-revoked-dav-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let seedVault = try createVault(name: "DAV Revoke Vault", password: "pw")
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        server.seed(path: "/Keepveil/Keepveil.kdbx", data: try seedVault.serialize())

        let config = WebDavConfig(
            url: "http://127.0.0.1:\(port)/dav/",
            username: "alice",
            password: "app-secret",
            remotePath: "/Keepveil/Keepveil.kdbx"
        )

        let store = VaultStore(canSync: true, publishesIdentities: false)
        store.prefs.proUnlocked = true
        store.prefs.proSource = "iap"
        try await store.setUpWebDav(config, masterPassword: "pw")
        XCTAssertEqual(store.sync, .idle)
        let initialEtag = store.prefs.etag
        XCTAssertNotNil(initialEtag)

        // Simulate Pro refund / revocation.
        store.prefs.proUnlocked = false
        store.prefs.proSource = nil
        store.handleProStateChanged(false)
        XCTAssertEqual(store.sync, .proRequired)

        // Edits after refund remain saved locally and are not uploaded to WebDAV.
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Offline After Refund", username: "u", password: "p",
            urls: ["https://refund.example"], notes: "", favorite: false, totp: nil
        ))
        await store.syncNow()
        XCTAssertEqual(store.sync, .proRequired)
        XCTAssertTrue(store.prefs.pendingUpload)
        XCTAssertEqual(store.prefs.etag, initialEtag)
        XCTAssertEqual(store.vault?.items().map(\.title), ["Offline After Refund"])

        // Locking and unlocking still works offline from the cached vault.
        store.lock()
        try await store.unlock(masterPassword: "pw")
        XCTAssertTrue(store.isUnlocked)
        XCTAssertEqual(store.vault?.items().map(\.title), ["Offline After Refund"])
        await store.syncNow()
        XCTAssertEqual(store.sync, .proRequired)

        // Re-unlocking Pro resumes WebDAV sync and uploads pending changes.
        store.prefs.proUnlocked = true
        store.prefs.proSource = "iap"
        await store.syncNow()
        XCTAssertEqual(store.sync, .idle)
        XCTAssertFalse(store.prefs.pendingUpload)
        XCTAssertNotEqual(store.prefs.etag, initialEtag)

        // Refunded user can always export and migrate to free iCloud / Files sync.
        store.prefs.proUnlocked = false
        store.prefs.proSource = nil
        store.handleProStateChanged(false)
        XCTAssertEqual(store.sync, .proRequired)

        let exportURL = dir.appendingPathComponent("MigratedAfterRefund.kdbx")
        try VaultFile.write(try await store.serializeCurrentVault(), to: exportURL)
        try await store.switchToExportedFile(exportURL)
        XCTAssertEqual(store.sync, .idle)
        if case let .file(_, name) = store.prefs.source {
            XCTAssertEqual(name, "MigratedAfterRefund.kdbx")
        } else {
            XCTFail("Expected .file source after exporting refunded WebDAV vault")
        }
        let exported = try openVault(bytes: try VaultFile.read(exportURL), password: "pw")
        XCTAssertEqual(exported.items().map(\.title), ["Offline After Refund"])
    }

    #if DEBUG
    func testDebugSimulatedRevocationPersistsAcrossReinit() {
        let prefs = Prefs()
        prefs.resetProForTesting()
        defer { prefs.resetProForTesting() }

        let store = EntitlementStore(prefs: prefs, listenToTransactions: false)
        store.applyEntitlement(hasIAP: true, hasLegacy: false, appTransactionVerified: true)
        XCTAssertTrue(store.isPro)

        store.debugSimulateRevoked()
        XCTAssertFalse(store.isPro)
        XCTAssertFalse(prefs.proUnlocked)
        XCTAssertTrue(prefs.debugSimulatingRevoked)

        // Simulates app restart: simulated revocation must survive re-initialization.
        let reloaded = EntitlementStore(prefs: prefs, listenToTransactions: false)
        XCTAssertFalse(reloaded.isPro)
        XCTAssertTrue(reloaded.debugSimulatingRevoked)

        reloaded.debugForceUnlockPro()
        XCTAssertTrue(reloaded.isPro)
        XCTAssertTrue(prefs.proUnlocked)
        XCTAssertFalse(prefs.debugSimulatingRevoked)
    }
    #endif

    func testRealStoreKitPurchaseRefundAndWebDavFlow() async throws {
        let testBundle = Bundle(for: KeepveilTests.self)
        let configURL = try XCTUnwrap(
            testBundle.url(forResource: "Keepveil", withExtension: "storekit"),
            "Keepveil.storekit must be bundled in KeepveilTests resources"
        )
        let session = try SKTestSession(contentsOf: configURL)
        session.resetToDefaultState()
        session.disableDialogs = true
        session.clearTransactions()
        defer { session.clearTransactions() }

        let prefs = Prefs()
        prefs.resetProForTesting()
        let store = VaultStore(canSync: true, publishesIdentities: false)
        let entitlements = EntitlementStore(prefs: store.prefs, listenToTransactions: true)
        entitlements.onProStateChanged = { store.handleProStateChanged($0) }

        // 1. Load real StoreKit 2 product from Keepveil.storekit
        await entitlements.loadProduct()
        XCTAssertEqual(entitlements.product?.id, ProProduct.id)
        XCTAssertEqual(entitlements.product?.displayPrice, "$9.99")
        XCTAssertFalse(entitlements.isPro)

        // 2. Complete real StoreKit 2 purchase
        await entitlements.purchase()
        XCTAssertTrue(entitlements.isPro, "Purchase error: \(entitlements.errorMessage ?? "none")")
        XCTAssertTrue(store.prefs.proUnlocked)
        XCTAssertEqual(store.prefs.proSource, "iap")
        let initialTx = try XCTUnwrap(session.allTransactions().first(where: { $0.productIdentifier == ProProduct.id }))
        let txID = initialTx.identifier

        // 3. Bind Mock WebDAV and sync an initial item
        let seedVault = try createVault(name: "SK DAV Vault", password: "pw")
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        server.seed(path: "/Keepveil/Keepveil.kdbx", data: try seedVault.serialize())

        let config = WebDavConfig(
            url: "http://127.0.0.1:\(port)/dav/",
            username: "alice",
            password: "app-secret",
            remotePath: "/Keepveil/Keepveil.kdbx"
        )
        try await store.setUpWebDav(config, masterPassword: "pw")
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Before Real Refund", username: "u1", password: "p1",
            urls: ["https://before.example"], notes: "", favorite: false, totp: nil
        ))
        await store.syncNow()
        XCTAssertEqual(store.sync, .idle)
        XCTAssertFalse(store.prefs.pendingUpload)
        let etagBeforeRefund = store.prefs.etag
        XCTAssertNotNil(etagBeforeRefund)

        // 4. Issue real StoreKit 2 refund (revocationDate via Transaction.updates)
        try session.refundTransaction(identifier: txID)
        let revokeDeadline = Date().addingTimeInterval(5)
        while (entitlements.isPro || store.sync != .proRequired) && Date() < revokeDeadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertFalse(entitlements.isPro, "Expected Transaction.updates revocation to turn off Pro")
        XCTAssertFalse(store.prefs.proUnlocked)
        XCTAssertEqual(store.sync, .proRequired)

        var activeEntitlementCount = 0
        for await result in Transaction.currentEntitlements {
            if case let .verified(tx) = result, tx.productID == ProProduct.id && tx.revocationDate == nil {
                activeEntitlementCount += 1
            }
        }
        XCTAssertEqual(activeEntitlementCount, 0)

        // 5. Offline edits while refunded stay local and do not upload
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Offline After Real Refund", username: "u2", password: "p2",
            urls: ["https://offline.example"], notes: "", favorite: false, totp: nil
        ))
        await store.syncNow()
        XCTAssertEqual(store.sync, .proRequired)
        XCTAssertTrue(store.prefs.pendingUpload)
        XCTAssertEqual(store.prefs.etag, etagBeforeRefund)

        // Unlock offline from cached vault succeeds and retains edits
        store.lock()
        try await store.unlock(masterPassword: "pw")
        XCTAssertTrue(store.isUnlocked)
        XCTAssertTrue(store.vault?.items().map(\.title).contains("Offline After Real Refund") == true)

        // 6. Re-purchase via real StoreKit 2 and confirm WebDAV sync auto-resumes & uploads pending edit
        await entitlements.purchase()
        XCTAssertTrue(entitlements.isPro, "Repurchase error: \(entitlements.errorMessage ?? "none")")
        XCTAssertTrue(store.prefs.proUnlocked)

        let resumeDeadline = Date().addingTimeInterval(5)
        while (store.sync != .idle || store.prefs.pendingUpload) && Date() < resumeDeadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertEqual(store.sync, .idle)
        XCTAssertFalse(store.prefs.pendingUpload)
        XCTAssertNotEqual(store.prefs.etag, etagBeforeRefund)

        // 7. Verify AppStore.sync() restore path
        await entitlements.restore()
        XCTAssertTrue(entitlements.isPro)
        XCTAssertEqual(entitlements.statusMessage, L("pro_restored"))
    }

    func testLocalToWebDavInitialUploadAndConflictModes() async throws {
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        let baseURL = "http://127.0.0.1:\(port)/dav/"

        // 1. Local vault -> empty WebDAV path (404): requires explicit confirmation before uploading.
        let store = VaultStore(canSync: true, publishesIdentities: false)
        store.prefs.proUnlocked = true
        try await store.createLocalVault(name: "Phone Only", masterPassword: "pw")
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Local Item", username: "u1", password: "p1",
            urls: ["https://local.example"], notes: "", favorite: false, totp: nil
        ))
        let newCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/NewVault.kdbx")

        // Negative: wrong master password refuses confirmation/upload and keeps local vault intact.
        do {
            try await store.setUpWebDav(newCfg, masterPassword: "wrong-pw")
            XCTFail("Expected wrong master password error on initial WebDAV upload")
        } catch {
            XCTAssertEqual(error.vaultMessage, L("err_wrong_password"))
        }
        XCTAssertEqual(store.prefs.source, .local(name: "Phone Only.kdbx"))
        let localCacheAfterFail = try Prefs.cacheDirectory.appendingPathComponent("vault.kdbx").resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(localCacheAfterFail.isExcludedFromBackup, false)
        do {
            _ = try await offMain { try webdavFetch(config: newCfg) }
            XCTFail("Expected remote path to remain absent after wrong password")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "not-found")
        }

        // Unconfirmed (.auto) on 404 throws confirmation without uploading or changing source.
        do {
            try await store.setUpWebDav(newCfg, masterPassword: "pw", mode: .auto)
            XCTFail("Expected WebDavRemoteNotFoundConfirmation on 404 when unlocked")
        } catch let missing as WebDavRemoteNotFoundConfirmation {
            XCTAssertEqual(missing.remotePath, "/Keepveil/NewVault.kdbx")
        }
        XCTAssertEqual(store.prefs.source, .local(name: "Phone Only.kdbx"))
        let localCacheAfterUnconfirmed = try Prefs.cacheDirectory.appendingPathComponent("vault.kdbx").resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(localCacheAfterUnconfirmed.isExcludedFromBackup, false)
        do {
            _ = try await offMain { try webdavFetch(config: newCfg) }
            XCTFail("Expected remote path to remain absent before user confirmation")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "not-found")
        }

        // Confirmed (.uploadCurrent) uploads local vault and enables backup exclusion.
        try await store.setUpWebDav(newCfg, masterPassword: "pw", mode: .uploadCurrent)
        XCTAssertTrue(store.isWebDav)
        XCTAssertNotNil(store.prefs.etag)
        XCTAssertFalse(store.prefs.pendingUpload)
        let cacheValues = try Prefs.cacheDirectory.appendingPathComponent("vault.kdbx").resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(cacheValues.isExcludedFromBackup, true)
        let uploaded = try await offMain { try webdavFetch(config: newCfg) }
        let remoteAfterInit = try openVault(bytes: uploaded.bytes, password: "pw")
        XCTAssertEqual(remoteAfterInit.items().map(\.title), ["Local Item"])

        // Without an unlocked vault, 404 keeps returning not-found.
        let unconfiguredStore = VaultStore(canSync: true, publishesIdentities: false)
        unconfiguredStore.prefs.clear()
        let missingCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/NeverCreated.kdbx")
        do {
            try await unconfiguredStore.setUpWebDav(missingCfg, masterPassword: "pw")
            XCTFail("Expected not-found when no vault is unlocked")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "not-found")
        }

        // Negative: different master passwords between local (pwA) and remote (pwB) report canMerge == false.
        let diffRemote = try createVault(name: "Diff PW Server", password: "pwB")
        _ = try diffRemote.saveItem(input: ItemInput(
            id: nil, title: "Remote B", username: "rb", password: "rpb",
            urls: ["https://b.example"], notes: "", favorite: false, totp: nil
        ))
        server.seed(path: "/Keepveil/DiffPw.kdbx", data: try diffRemote.serialize())
        let diffStore = VaultStore(canSync: true, publishesIdentities: false)
        diffStore.prefs.proUnlocked = true
        try await diffStore.createLocalVault(name: "Phone A", masterPassword: "pwA")
        _ = try await diffStore.saveItem(ItemInput(
            id: nil, title: "Local A", username: "la", password: "lpa",
            urls: ["https://a.example"], notes: "", favorite: false, totp: nil
        ))
        let diffCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/DiffPw.kdbx")
        do {
            try await diffStore.setUpWebDav(diffCfg, masterPassword: "pwA", mode: .auto)
            XCTFail("Expected err_wrong_password when remote uses pwB")
        } catch {
            XCTAssertEqual(error.vaultMessage, L("err_wrong_password"))
        }
        XCTAssertEqual(diffStore.prefs.source, .local(name: "Phone A.kdbx"))
        do {
            try await diffStore.setUpWebDav(diffCfg, masterPassword: "pwB", mode: .auto)
            XCTFail("Expected WebDavExistingVaultConflict with canMerge == false")
        } catch let conflict as WebDavExistingVaultConflict {
            XCTAssertFalse(conflict.canMerge)
        }

        // 2. Local vault -> existing WebDAV vault (same password): auto throws conflict, merge combines both.
        let existingVault = try createVault(name: "Existing Server", password: "pw")
        _ = try existingVault.saveItem(input: ItemInput(
            id: nil, title: "Server Item", username: "s1", password: "sp1",
            urls: ["https://server.example"], notes: "", favorite: false, totp: nil
        ))
        server.seed(path: "/Keepveil/Existing.kdbx", data: try existingVault.serialize())

        let mergeStore = VaultStore(canSync: true, publishesIdentities: false)
        mergeStore.prefs.proUnlocked = true
        try await mergeStore.createLocalVault(name: "Phone Merge", masterPassword: "pw")
        _ = try await mergeStore.saveItem(ItemInput(
            id: nil, title: "Phone Item", username: "p1", password: "pp1",
            urls: ["https://phone.example"], notes: "", favorite: false, totp: nil
        ))
        let existingCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/Existing.kdbx")
        do {
            try await mergeStore.setUpWebDav(existingCfg, masterPassword: "pw", mode: .auto)
            XCTFail("Expected WebDavExistingVaultConflict")
        } catch let conflict as WebDavExistingVaultConflict {
            XCTAssertTrue(conflict.canMerge)
        }

        try await mergeStore.setUpWebDav(existingCfg, masterPassword: "pw", mode: .mergeWithCurrent)
        XCTAssertEqual(Set(mergeStore.vault?.items().map(\.title) ?? []), ["Phone Item", "Server Item"])
        await mergeStore.syncNow()
        XCTAssertEqual(mergeStore.sync, .idle)
        let mergedDownload = try await offMain { try webdavFetch(config: existingCfg) }
        let mergedRemote = try openVault(bytes: mergedDownload.bytes, password: "pw")
        XCTAssertEqual(Set(mergedRemote.items().map(\.title)), ["Phone Item", "Server Item"])

        // 3. Local vault -> existing WebDAV vault with replaceCurrent keeps only server vault.
        let replaceStore = VaultStore(canSync: true, publishesIdentities: false)
        replaceStore.prefs.proUnlocked = true
        try await replaceStore.createLocalVault(name: "Phone Replace", masterPassword: "pw")
        _ = try await replaceStore.saveItem(ItemInput(
            id: nil, title: "Temp Item", username: "t1", password: "tp1",
            urls: ["https://temp.example"], notes: "", favorite: false, totp: nil
        ))
        let serverOnlyVault = try createVault(name: "Server Only", password: "pw")
        _ = try serverOnlyVault.saveItem(input: ItemInput(
            id: nil, title: "Only Server", username: "os", password: "osp",
            urls: ["https://only.example"], notes: "", favorite: false, totp: nil
        ))
        server.seed(path: "/Keepveil/Replace.kdbx", data: try serverOnlyVault.serialize())
        let replaceCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/Replace.kdbx")
        try await replaceStore.setUpWebDav(replaceCfg, masterPassword: "pw", mode: .replaceCurrent)
        XCTAssertEqual(replaceStore.vault?.items().map(\.title), ["Only Server"])
    }

    func testWebDavMergeUploadsWhenRemoteEmptyOlderOrLocalEdited() async throws {
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        let baseURL = "http://127.0.0.1:\(port)/dav/"

        // Scenario 1: remote is empty (0 items), local has an item.
        let emptyRemote = try createVault(name: "Empty Remote", password: "pw")
        server.seed(path: "/Keepveil/Empty.kdbx", data: try emptyRemote.serialize())
        let emptyCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/Empty.kdbx")

        let s1 = VaultStore(canSync: false, publishesIdentities: false)
        s1.prefs.clear()
        s1.prefs.proUnlocked = true
        try await s1.createLocalVault(name: "Local NonEmpty", masterPassword: "pw")
        _ = try await s1.saveItem(ItemInput(
            id: nil, title: "Only Local", username: "u1", password: "p1",
            urls: ["https://only-local.example"], notes: "", favorite: false, totp: nil
        ))
        try await s1.setUpWebDav(emptyCfg, masterPassword: "pw", mode: .mergeWithCurrent)
        XCTAssertTrue(s1.prefs.pendingUpload, "Remote empty: pendingUpload must be true after merge")
        XCTAssertTrue(s1.vault?.pendingUpload() == true)

        let s1Sync = VaultStore(canSync: true, publishesIdentities: false)
        try await s1Sync.unlock(masterPassword: "pw")
        await s1Sync.syncNow()
        XCTAssertEqual(s1Sync.sync, .idle)
        XCTAssertFalse(s1Sync.prefs.pendingUpload)
        let remote1 = try openVault(bytes: try await offMain { try webdavFetch(config: emptyCfg) }.bytes, password: "pw")
        XCTAssertEqual(remote1.items().map(\.title), ["Only Local"])

        // Scenario 2: remote is an older snapshot of local (local added + edited items).
        let baseVault = try createVault(name: "Snapshot", password: "pw")
        let baseItemId = try baseVault.saveItem(input: ItemInput(
            id: nil, title: "Base Item", username: "u", password: "old-password",
            urls: ["https://base.example"], notes: "", favorite: false, totp: nil
        ))
        let snapshotBytes = try baseVault.serialize()
        server.seed(path: "/Keepveil/Older.kdbx", data: snapshotBytes)
        let olderCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/Older.kdbx")

        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        let s2 = VaultStore(canSync: false, publishesIdentities: false)
        s2.prefs.clear()
        s2.prefs.proUnlocked = true
        try snapshotBytes.write(to: cacheURL, options: .atomic)
        s2.prefs.source = .local(name: "Snapshot.kdbx")
        try await s2.unlock(masterPassword: "pw")
        try await Task.sleep(for: .milliseconds(1100))
        _ = try await s2.saveItem(ItemInput(
            id: baseItemId, title: "Base Item", username: "u", password: "new-password",
            urls: ["https://base.example"], notes: "edited locally", favorite: false, totp: nil
        ))
        _ = try await s2.saveItem(ItemInput(
            id: nil, title: "Added Locally", username: "u2", password: "p2",
            urls: ["https://added.example"], notes: "", favorite: false, totp: nil
        ))
        try await s2.setUpWebDav(olderCfg, masterPassword: "pw", mode: .mergeWithCurrent)
        XCTAssertTrue(s2.prefs.pendingUpload, "Remote older: pendingUpload must be true after merge")
        XCTAssertTrue(s2.vault?.pendingUpload() == true)

        let s2Sync = VaultStore(canSync: true, publishesIdentities: false)
        try await s2Sync.unlock(masterPassword: "pw")
        await s2Sync.syncNow()
        XCTAssertEqual(s2Sync.sync, .idle)
        XCTAssertFalse(s2Sync.prefs.pendingUpload)
        let remote2 = try openVault(bytes: try await offMain { try webdavFetch(config: olderCfg) }.bytes, password: "pw")
        XCTAssertEqual(Set(remote2.items().map(\.title)), ["Base Item", "Added Locally"])
        XCTAssertEqual(remote2.item(id: baseItemId)?.password, "new-password")

        // Scenario 3: local has unsynced edits on a WebDAV source and merges with the remote.
        let s3Remote = try createVault(name: "Edited Sync", password: "pw")
        _ = try s3Remote.saveItem(input: ItemInput(
            id: nil, title: "Shared Base", username: "sb", password: "sbp",
            urls: ["https://shared.example"], notes: "", favorite: false, totp: nil
        ))
        let s3BaseBytes = try s3Remote.serialize()
        server.seed(path: "/Keepveil/Unsynced.kdbx", data: s3BaseBytes)
        let unsyncedCfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/Unsynced.kdbx")

        let s3 = VaultStore(canSync: false, publishesIdentities: false)
        s3.prefs.clear()
        s3.prefs.proUnlocked = true
        try s3BaseBytes.write(to: cacheURL, options: .atomic)
        try s3.prefs.setWebdav(unsyncedCfg)
        s3.prefs.etag = nil
        s3.prefs.pendingUpload = false
        try await s3.unlock(masterPassword: "pw")
        _ = try await s3.saveItem(ItemInput(
            id: nil, title: "Unsynced Local Edit", username: "ul", password: "ulp",
            urls: ["https://unsynced.example"], notes: "", favorite: false, totp: nil
        ))
        XCTAssertTrue(s3.prefs.pendingUpload)
        try await s3.setUpWebDav(unsyncedCfg, masterPassword: "pw", mode: .mergeWithCurrent)
        XCTAssertTrue(s3.prefs.pendingUpload, "Local unsynced edit: pendingUpload must be true after merge")

        let s3Sync = VaultStore(canSync: true, publishesIdentities: false)
        try await s3Sync.unlock(masterPassword: "pw")
        await s3Sync.syncNow()
        XCTAssertEqual(s3Sync.sync, .idle)
        XCTAssertFalse(s3Sync.prefs.pendingUpload)
        let remote3 = try openVault(bytes: try await offMain { try webdavFetch(config: unsyncedCfg) }.bytes, password: "pw")
        XCTAssertEqual(Set(remote3.items().map(\.title)), ["Shared Base", "Unsynced Local Edit"])
    }

    func testLockDuringWebDavConnectPreservesLocalCacheAndSource() async throws {
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        let baseURL = "http://127.0.0.1:\(port)/dav/"

        let remoteVault = try createVault(name: "Remote Vault", password: "pw")
        _ = try remoteVault.saveItem(input: ItemInput(
            id: nil, title: "Remote Only", username: "r", password: "rp",
            urls: ["https://remote.example"], notes: "", favorite: false, totp: nil
        ))
        server.seed(path: "/Keepveil/LockRace.kdbx", data: try remoteVault.serialize())
        let cfg = WebDavConfig(url: baseURL, username: "alice", password: "app-secret", remotePath: "/Keepveil/LockRace.kdbx")
        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")

        for mode in [WebDavConnectMode.auto, .mergeWithCurrent] {
            let store = VaultStore(canSync: true, publishesIdentities: false)
            store.prefs.clear()
            store.prefs.proUnlocked = true
            try await store.createLocalVault(name: "My Local", masterPassword: "pw")
            _ = try await store.saveItem(ItemInput(
                id: nil, title: "Precious Local", username: "l", password: "lp",
                urls: ["https://local.example"], notes: "", favorite: false, totp: nil
            ))
            let beforeBytes = try Data(contentsOf: cacheURL)
            let beforeSource = store.prefs.source

            server.onGetBeforeResponse = { _ in
                let done = DispatchSemaphore(value: 0)
                Task { @MainActor in
                    store.lock()
                    done.signal()
                }
                done.wait()
            }

            do {
                try await store.setUpWebDav(cfg, masterPassword: "pw", mode: mode)
                XCTFail("Expected locked error when vault locks mid-connect for mode \(mode)")
            } catch let VaultError.Failed(code, _) {
                XCTAssertEqual(code, "locked")
            }

            server.onGetBeforeResponse = nil
            XCTAssertEqual(try Data(contentsOf: cacheURL), beforeBytes, "Local cache bytes must not change for mode \(mode)")
            XCTAssertEqual(store.prefs.source, beforeSource, "Source must remain .local for mode \(mode)")
            XCTAssertFalse(store.isUnlocked)
        }
    }

    func testUpgradeFixesLocalCacheBackupExclusionOnInitAndUnlock() async throws {
        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.createLocalVault(name: "Upgrade Local", masterPassword: "pw")
        store.lock()

        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        func setExcluded(_ excluded: Bool) throws {
            var url = cacheURL
            var values = URLResourceValues()
            values.isExcludedFromBackup = excluded
            try url.setResourceValues(values)
        }

        func readExcluded() throws -> Bool? {
            let freshURL = URL(fileURLWithPath: cacheURL.path)
            return try freshURL.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
        }

        // Simulate legacy v1.0 / 1.1.0(10) cache marked excluded from backup -> fixed on init.
        try setExcluded(true)
        XCTAssertEqual(try readExcluded(), true)
        let reinit = VaultStore(canSync: true, publishesIdentities: false)
        XCTAssertEqual(try readExcluded(), false)

        // Simulate flag still true prior to unlock -> fixed on unlock without any edits.
        try setExcluded(true)
        XCTAssertEqual(try readExcluded(), true)
        try await reinit.unlock(masterPassword: "pw")
        XCTAssertEqual(try readExcluded(), false)
    }

    func testEntitlementLegacyRefundSandboxEnvironmentAndConcurrentPurchase() async throws {
        let prefs = Prefs()
        prefs.resetProForTesting()
        defer { prefs.resetProForTesting() }

        // #7: Legacy buyer who also has an IAP retains Pro with source="legacy" after IAP refund.
        let legacyAndIAP = EntitlementStore(
            prefs: prefs,
            listenToTransactions: false,
            appTransactionProvider: {
                VerifiedAppTransactionInfo(originalAppVersion: "1", isProduction: true)
            },
            currentEntitlementsProvider: { true }
        )
        await legacyAndIAP.refreshEntitlements(checkLegacyAppTransaction: true)
        XCTAssertTrue(legacyAndIAP.isPro)
        XCTAssertFalse(legacyAndIAP.isLegacyBuyer)
        XCTAssertEqual(prefs.proSource, "iap")
        XCTAssertTrue(prefs.legacyAppTransactionChecked)
        XCTAssertTrue(prefs.legacyPaidBuyer)

        // prefs.clear() must preserve legacyPaidBuyer.
        prefs.clear()
        XCTAssertTrue(prefs.legacyPaidBuyer)
        XCTAssertTrue(prefs.legacyAppTransactionChecked)

        // Simulate IAP refund -> legacyPaidBuyer keeps Pro and flips proSource to "legacy".
        legacyAndIAP.applyEntitlement(hasIAP: false, hasLegacy: false, appTransactionVerified: false)
        XCTAssertTrue(legacyAndIAP.isPro)
        XCTAssertTrue(legacyAndIAP.isLegacyBuyer)
        XCTAssertTrue(prefs.proUnlocked)
        XCTAssertEqual(prefs.proSource, "legacy")

        // resetProForTesting() must clear legacyPaidBuyer.
        prefs.resetProForTesting()
        XCTAssertFalse(prefs.legacyPaidBuyer)
        XCTAssertFalse(prefs.legacyAppTransactionChecked)

        // #8: Non-production environments (TestFlight / Sandbox) never persist legacy check flags.
        let sandboxStore = EntitlementStore(
            prefs: prefs,
            listenToTransactions: false,
            appTransactionProvider: {
                VerifiedAppTransactionInfo(originalAppVersion: "1.0", isProduction: false)
            },
            currentEntitlementsProvider: { false }
        )
        await sandboxStore.refreshEntitlements(checkLegacyAppTransaction: true)
        XCTAssertFalse(prefs.legacyAppTransactionChecked)
        XCTAssertFalse(prefs.legacyPaidBuyer)
        XCTAssertFalse(sandboxStore.isPro)

        let sandboxLegacyVersion = EntitlementStore(
            prefs: prefs,
            listenToTransactions: false,
            appTransactionProvider: {
                VerifiedAppTransactionInfo(originalAppVersion: "1", isProduction: false)
            },
            currentEntitlementsProvider: { false }
        )
        await sandboxLegacyVersion.refreshEntitlements(checkLegacyAppTransaction: true)
        XCTAssertFalse(prefs.legacyAppTransactionChecked)
        XCTAssertFalse(prefs.legacyPaidBuyer)

        // Subsequent production check still executes and persists both flags.
        let prodStore = EntitlementStore(
            prefs: prefs,
            listenToTransactions: false,
            appTransactionProvider: {
                VerifiedAppTransactionInfo(originalAppVersion: "1", isProduction: true)
            },
            currentEntitlementsProvider: { false }
        )
        await prodStore.refreshEntitlements(checkLegacyAppTransaction: true)
        XCTAssertTrue(prefs.legacyAppTransactionChecked)
        XCTAssertTrue(prefs.legacyPaidBuyer)
        XCTAssertTrue(prodStore.isPro)
        XCTAssertTrue(prodStore.isLegacyBuyer)

        // #6: A slow refresh started before a completed purchase must not revoke Pro.
        prefs.resetProForTesting()
        final class ContinuationGate: @unchecked Sendable {
            private let lock = NSLock()
            private var cont: CheckedContinuation<VerifiedAppTransactionInfo?, Never>?
            private var enteredCont: CheckedContinuation<Void, Never>?
            private var entered = false

            func waitForEntry() async {
                await withCheckedContinuation { c in
                    lock.lock()
                    if entered {
                        lock.unlock()
                        c.resume()
                    } else {
                        enteredCont = c
                        lock.unlock()
                    }
                }
            }

            func suspend() async -> VerifiedAppTransactionInfo? {
                await withCheckedContinuation { c in
                    lock.lock()
                    entered = true
                    cont = c
                    let waiter = enteredCont
                    enteredCont = nil
                    lock.unlock()
                    waiter?.resume()
                }
            }

            func resume(_ info: VerifiedAppTransactionInfo?) {
                lock.lock()
                let c = cont
                cont = nil
                lock.unlock()
                c?.resume(returning: info)
            }
        }

        let gate = ContinuationGate()
        let raceStore = EntitlementStore(
            prefs: prefs,
            listenToTransactions: false,
            appTransactionProvider: {
                await gate.suspend()
            },
            currentEntitlementsProvider: {
                // Simulate stale/empty entitlement read during the race.
                false
            }
        )
        let refreshTask = Task {
            await raceStore.refreshEntitlements(checkLegacyAppTransaction: true)
        }
        await gate.waitForEntry()
        // Purchase completes while refreshEntitlements is awaiting AppTransaction.
        raceStore.recordVerifiedPurchase()
        XCTAssertTrue(raceStore.isPro)
        XCTAssertEqual(prefs.proSource, "iap")

        gate.resume(VerifiedAppTransactionInfo(originalAppVersion: "11", isProduction: true))
        await refreshTask.value
        XCTAssertTrue(raceStore.isPro, "Slow refresh must not revoke a purchase completed mid-refresh")
        XCTAssertTrue(prefs.proUnlocked)
        XCTAssertEqual(prefs.proSource, "iap")
    }

    func testSwitchToExportedFilePreservesNewerInMemoryEditsAndClearsPendingUpload() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-export-race-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.createLocalVault(name: "Export Race", masterPassword: "pw")
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Initial", username: "u1", password: "p1",
            urls: ["https://initial.example"], notes: "", favorite: false, totp: nil
        ))

        // Snapshot an older export copy before another edit lands in memory.
        let staleExportBytes = try await store.serializeCurrentVault()
        _ = try await store.saveItem(ItemInput(
            id: nil, title: "Added While Picker Open", username: "u2", password: "p2",
            urls: ["https://newer.example"], notes: "", favorite: false, totp: nil
        ))
        XCTAssertTrue(store.vault?.pendingUpload() == true)

        let exportURL = dir.appendingPathComponent("StaleExport.kdbx")
        try VaultFile.write(staleExportBytes, to: exportURL)
        try await store.switchToExportedFile(exportURL)

        XCTAssertFalse(store.prefs.pendingUpload)
        XCTAssertFalse(store.vault?.pendingUpload() == true, "Rust pending_upload must be cleared via markUploaded()")
        let onDisk = try openVault(bytes: try VaultFile.read(exportURL), password: "pw")
        XCTAssertEqual(Set(onDisk.items().map(\.title)), ["Initial", "Added While Picker Open"])

        store.lock()
        try await store.unlock(masterPassword: "pw")
        XCTAssertEqual(Set(store.vault?.items().map(\.title) ?? []), ["Initial", "Added While Picker Open"])
    }

    func testSetUpFileGuardsAgainstLockedExistingSourceAndSignOut() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-setupfile-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let externalVault = try createVault(name: "External", password: "pw")
        _ = try externalVault.saveItem(input: ItemInput(
            id: nil, title: "External Item", username: "e", password: "ep",
            urls: ["https://external.example"], notes: "", favorite: false, totp: nil
        ))
        let externalURL = dir.appendingPathComponent("External.kdbx")
        try VaultFile.write(try externalVault.serialize(), to: externalURL)

        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.createLocalVault(name: "Local Keep", masterPassword: "pw")
        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        let beforeBytes = try Data(contentsOf: cacheURL)
        let beforeSource = store.prefs.source
        store.lock()

        do {
            try await store.setUpFile(externalURL, masterPassword: "pw")
            XCTFail("Expected locked error when existing vault is locked during setUpFile")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "locked")
        }
        XCTAssertEqual(try Data(contentsOf: cacheURL), beforeBytes)
        XCTAssertEqual(store.prefs.source, beforeSource)
        XCTAssertFalse(store.isUnlocked)

        // Happy path: sign out deletes cache, then unconfigured setUpFile succeeds.
        store.signOut()
        XCTAssertFalse(FileManager.default.fileExists(atPath: cacheURL.path))
        try await store.setUpFile(externalURL, masterPassword: "pw")
        XCTAssertTrue(store.isUnlocked)
        XCTAssertEqual(store.vault?.items().map(\.title), ["External Item"])
    }

    func testConcurrentAppTransactionChecksAreCoalesced() async throws {
        let prefs = Prefs()
        prefs.resetProForTesting()
        defer { prefs.resetProForTesting() }

        final class CounterGate: @unchecked Sendable {
            private let lock = NSLock()
            private(set) var calls = 0
            private var cont: CheckedContinuation<VerifiedAppTransactionInfo?, Never>?
            private var enteredCont: CheckedContinuation<Void, Never>?

            func waitForEntry() async {
                await withCheckedContinuation { c in
                    lock.lock()
                    if calls > 0 {
                        lock.unlock()
                        c.resume()
                    } else {
                        enteredCont = c
                        lock.unlock()
                    }
                }
            }

            func suspend() async -> VerifiedAppTransactionInfo? {
                await withCheckedContinuation { c in
                    lock.lock()
                    calls += 1
                    cont = c
                    let waiter = enteredCont
                    enteredCont = nil
                    lock.unlock()
                    waiter?.resume()
                }
            }

            func resume(_ info: VerifiedAppTransactionInfo?) {
                lock.lock()
                let c = cont
                cont = nil
                lock.unlock()
                c?.resume(returning: info)
            }
        }

        let gate = CounterGate()
        let store = EntitlementStore(
            prefs: prefs,
            listenToTransactions: false,
            appTransactionProvider: { await gate.suspend() },
            currentEntitlementsProvider: { false }
        )
        let t1 = Task { await store.refreshEntitlements(checkLegacyAppTransaction: true) }
        await gate.waitForEntry()
        let t2 = Task { await store.refreshEntitlements(checkLegacyAppTransaction: true) }
        try await Task.sleep(for: .milliseconds(50))
        gate.resume(VerifiedAppTransactionInfo(originalAppVersion: "1", isProduction: true))
        await t1.value
        await t2.value

        XCTAssertEqual(gate.calls, 1, "Concurrent AppTransaction checks must coalesce into one request")
        XCTAssertTrue(store.isPro)
        XCTAssertTrue(store.isLegacyBuyer)
    }

    private final class OffMainPauseGate: @unchecked Sendable {
        private let lock = NSLock()
        private var entered = false
        private var enteredCont: CheckedContinuation<Void, Never>?
        private let resumeSem = DispatchSemaphore(value: 0)

        func pauseFromBackground() {
            lock.lock()
            entered = true
            let waiter = enteredCont
            enteredCont = nil
            lock.unlock()
            waiter?.resume()
            resumeSem.wait()
        }

        func waitUntilPaused() async {
            await withCheckedContinuation { c in
                lock.lock()
                if entered {
                    lock.unlock()
                    c.resume()
                } else {
                    enteredCont = c
                    lock.unlock()
                }
            }
        }

        func resume() {
            resumeSem.signal()
        }
    }

    private func makeRefreshedBookmark(for fileURL: URL, oldBookmark: Data) throws -> Data {
        let candidates: [Data] = [
            try fileURL.bookmarkData(options: .minimalBookmark, includingResourceValuesForKeys: nil, relativeTo: nil),
            try fileURL.bookmarkData(options: [], includingResourceValuesForKeys: [.fileSizeKey], relativeTo: nil),
            try fileURL.bookmarkData(options: .minimalBookmark, includingResourceValuesForKeys: [.fileSizeKey, .contentModificationDateKey], relativeTo: nil),
        ]
        if let diff = candidates.first(where: { $0 != oldBookmark }) {
            return diff
        }
        // Fallback: touch a bookmark option with different resource metadata via symlink path if needed.
        let aliasDir = fileURL.deletingLastPathComponent().appendingPathComponent("alias-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: aliasDir, withIntermediateDirectories: true)
        let copyURL = aliasDir.appendingPathComponent(fileURL.lastPathComponent)
        try FileManager.default.copyItem(at: fileURL, to: copyURL)
        return try copyURL.bookmarkData()
    }

    private func makeTempFileVaultStore(dir: URL, name: String = "FileRace") async throws -> (VaultStore, URL, Data) {
        let fileURL = dir.appendingPathComponent("\(name).kdbx")
        let initial = try createVault(name: name, password: "pw")
        try VaultFile.write(try initial.serialize(), to: fileURL)
        let store = VaultStore(canSync: true, publishesIdentities: false)
        try await store.setUpFile(fileURL, masterPassword: "pw")
        guard case let .file(bookmark, _) = store.prefs.source else {
            throw XCTSkip("Expected .file source after setUpFile")
        }
        return (store, fileURL, bookmark)
    }

    // Test 8: bookmark refresh mid-save must still succeed and persist exactly one new item.
    func testSaveItemSucceedsWhenFileBookmarkRefreshesMidSave() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-bm-save-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let (store, fileURL, oldBookmark) = try await makeTempFileVaultStore(dir: dir)
        let newBookmark = try makeRefreshedBookmark(for: fileURL, oldBookmark: oldBookmark)
        XCTAssertNotEqual(newBookmark, oldBookmark, "Test requires distinct bookmark bytes")

        let gate = OffMainPauseGate()
        store.debugChangeOffMainHook = { gate.pauseFromBackground() }
        let saveTask = Task {
            try await store.saveItem(ItemInput(
                id: nil, title: "Bookmark Refresh Item", username: "u", password: "p",
                urls: ["https://bm.example"], notes: "", favorite: false, totp: nil
            ))
        }
        await gate.waitUntilPaused()
        store.prefs.updateFileBookmark(newBookmark)
        gate.resume()

        let id = try await saveTask.value
        XCTAssertFalse(id.isEmpty)
        XCTAssertEqual(store.vault?.items().map(\.title), ["Bookmark Refresh Item"])
        XCTAssertTrue(store.prefs.pendingUpload || store.vault?.pendingUpload() == false)

        store.lock()
        try await store.unlock(masterPassword: "pw")
        XCTAssertEqual(store.vault?.items().map(\.title), ["Bookmark Refresh Item"])
    }

    // Test 9: bookmark refresh + lock mid-save must still write cache and set pendingUpload.
    func testSaveItemPersistsCacheWhenBookmarkRefreshesThenLocksMidSave() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-bm-lock-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let (store, fileURL, oldBookmark) = try await makeTempFileVaultStore(dir: dir)
        let newBookmark = try makeRefreshedBookmark(for: fileURL, oldBookmark: oldBookmark)
        XCTAssertNotEqual(newBookmark, oldBookmark, "Test requires distinct bookmark bytes")

        let gate = OffMainPauseGate()
        store.debugChangeOffMainHook = { gate.pauseFromBackground() }
        let saveTask = Task {
            try await store.saveItem(ItemInput(
                id: nil, title: "Locked After Refresh", username: "u", password: "p",
                urls: ["https://bm-lock.example"], notes: "", favorite: false, totp: nil
            ))
        }
        await gate.waitUntilPaused()
        store.prefs.updateFileBookmark(newBookmark)
        store.lock()
        gate.resume()

        _ = try await saveTask.value
        XCTAssertTrue(store.prefs.pendingUpload)
        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        let cachedVault = try openVault(bytes: Data(contentsOf: cacheURL), password: "pw")
        XCTAssertEqual(cachedVault.items().map(\.title), ["Locked After Refresh"])

        try await store.unlock(masterPassword: "pw")
        XCTAssertEqual(store.vault?.items().map(\.title), ["Locked After Refresh"])
    }

    // Test 10: signOut mid-save must throw, not recreate cache, and leave prefs.source == nil.
    func testSaveItemThrowsAndDoesNotRecreateCacheWhenSignedOutMidSave() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-signout-save-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let (store, _, _) = try await makeTempFileVaultStore(dir: dir)
        let gate = OffMainPauseGate()
        store.debugChangeOffMainHook = { gate.pauseFromBackground() }
        let saveTask = Task {
            try await store.saveItem(ItemInput(
                id: nil, title: "Should Be Dropped", username: "u", password: "p",
                urls: [], notes: "", favorite: false, totp: nil
            ))
        }
        await gate.waitUntilPaused()
        store.signOut()
        gate.resume()

        do {
            _ = try await saveTask.value
            XCTFail("Expected locked error when signed out mid-save")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "locked")
        }
        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        XCTAssertFalse(FileManager.default.fileExists(atPath: cacheURL.path))
        XCTAssertNil(store.prefs.source)
    }

    // Test 11: signOut + create new local vault mid-save must throw and not overwrite new vault cache.
    func testSaveItemThrowsAndDoesNotOverwriteNewVaultWhenSwitchedMidSave() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("keepveil-ios-switch-save-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let (store, _, _) = try await makeTempFileVaultStore(dir: dir)
        let gate = OffMainPauseGate()
        store.debugChangeOffMainHook = { gate.pauseFromBackground() }
        let saveTask = Task {
            try await store.saveItem(ItemInput(
                id: nil, title: "Old Vault Item", username: "u", password: "p",
                urls: [], notes: "", favorite: false, totp: nil
            ))
        }
        await gate.waitUntilPaused()
        store.debugChangeOffMainHook = nil
        store.signOut()
        try await store.createLocalVault(name: "Fresh Local", masterPassword: "new-pw")
        let cacheURL = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
        let freshCacheBytes = try Data(contentsOf: cacheURL)
        gate.resume()

        do {
            _ = try await saveTask.value
            XCTFail("Expected locked error when switched to a new vault mid-save")
        } catch let VaultError.Failed(code, _) {
            XCTAssertEqual(code, "locked")
        }
        XCTAssertEqual(try Data(contentsOf: cacheURL), freshCacheBytes)
        XCTAssertEqual(store.vault?.name(), "Fresh Local")
        XCTAssertTrue(store.vault?.items().isEmpty == true)
    }

    func testSignOutAndCreateLocalVaultResetsPausedWebDavSyncStatus() async throws {
        let seedVault = try createVault(name: "DAV Reset", password: "pw")
        let seedBytes = try seedVault.serialize()
        let server = try MockWebDavServer(expectedUser: "alice", expectedPass: "app-secret")
        let port = try await server.start()
        defer { server.stop() }
        server.seed(path: "/Keepveil/Reset.kdbx", data: seedBytes)

        let config = WebDavConfig(
            url: "http://127.0.0.1:\(port)/dav/",
            username: "alice",
            password: "app-secret",
            remotePath: "/Keepveil/Reset.kdbx"
        )
        let store = VaultStore(canSync: true, publishesIdentities: false)
        store.prefs.proUnlocked = true
        try await store.setUpWebDav(config, masterPassword: "pw")
        XCTAssertTrue(store.isWebDav)

        store.prefs.proUnlocked = false
        store.handleProStateChanged(false)
        XCTAssertEqual(store.sync, .proRequired)

        store.signOut()
        XCTAssertEqual(store.sync, .idle)

        // Re-seed WebDAV paused state and switch directly via createLocalVault.
        store.prefs.proUnlocked = true
        try await store.setUpWebDav(config, masterPassword: "pw")
        store.prefs.proUnlocked = false
        await store.syncNow()
        XCTAssertEqual(store.sync, .proRequired)
        XCTAssertNotNil(try Keychain.get(.webdavPassword))

        try await store.createLocalVault(name: "Local After WebDAV", masterPassword: "pw")
        XCTAssertEqual(store.sync, .idle)
        XCTAssertEqual(store.prefs.source, .local(name: "Local After WebDAV.kdbx"))
        XCTAssertNil(try? Keychain.get(.webdavPassword))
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
    var onGetBeforeResponse: ((String) -> Void)?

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
            onGetBeforeResponse?(path)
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
