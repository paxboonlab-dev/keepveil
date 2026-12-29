import AuthenticationServices
import Combine
import Foundation

/// Runs blocking work from the Rust core (Argon2, network, file coordination) off the main thread.
func offMain<T>(_ work: @escaping () throws -> T) async throws -> T {
    try await Task.detached(priority: .userInitiated) { try work() }.value
}

enum WebDavConnectMode {
    case auto
    case mergeWithCurrent
    case replaceCurrent
    case uploadCurrent
}

struct WebDavExistingVaultConflict: Error {
    let canMerge: Bool
}

struct WebDavRemoteNotFoundConfirmation: Error, Equatable {
    let remotePath: String
}

/// The open vault and everything around it, shared by the app's screens and the AutoFill
/// extension (each process has its own instance).
///
/// The encrypted vault is cached in the app group, so unlocking works offline; every change is
/// written to the cache first and then synced in the background: to the WebDAV server, or merged
/// into the .kdbx file the user picked in the Files app. Sync state (ETag, unsent changes)
/// survives restarts through `Prefs`.
@MainActor
final class VaultStore: ObservableObject {
    enum State {
        case notConfigured
        case locked
        case unlocked(Vault)
    }

    enum SyncStatus: Equatable {
        case idle
        case syncing
        case proRequired
        case failed(String)
    }

    let prefs = Prefs()
    /// The AutoFill extension works from the cache only: it has no access to the picked file
    /// and should not spend its short life on the network.
    let canSync: Bool
    /// Whether to publish logins to the system credential store (QuickType suggestions).
    let publishesIdentities: Bool
    private let cache: URL

    @Published private(set) var state: State
    @Published private(set) var sync: SyncStatus = .idle
    /// Bumped whenever the items may have changed (edit, sync, unlock).
    @Published private(set) var revision = 0
    /// Bumped when the main app should politely call StoreKit's `requestReview`.
    @Published private(set) var reviewPromptNonce = 0

    private var syncing = false
    private var syncRequested = false
    private var sourceEpoch: UInt64 = 0
    private(set) var suppressAutoBiometric = false
    #if DEBUG
    var debugChangeOffMainHook: (@Sendable () -> Void)?
    #endif

    init(canSync: Bool = true, publishesIdentities: Bool = true) {
        self.canSync = canSync
        self.publishesIdentities = publishesIdentities
        let dir = Prefs.cacheDirectory
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        cache = dir.appendingPathComponent("vault.kdbx")
        state = prefs.source == nil ? .notConfigured : .locked
        syncCacheBackupPolicy()
    }

    var vault: Vault? {
        if case let .unlocked(v) = state { return v }
        return nil
    }

    var isUnlocked: Bool { vault != nil }

    var isWebDav: Bool {
        if case .webdav = prefs.source { return true }
        return false
    }

    var hasUnsyncedLocalData: Bool {
        if prefs.pendingUpload { return true }
        guard prefs.source?.isLocal == true else { return false }
        guard let vault else { return true }
        return !vault.items().isEmpty || !vault.trashedItems().isEmpty
    }

    // MARK: - Setup

    /// First run (or migration from Settings) with WebDAV.
    /// If the remote path does not exist yet and a vault is currently unlocked, verifies the
    /// master password and requests confirmation before uploading to that WebDAV path.
    func setUpWebDav(_ config: WebDavConfig, masterPassword: String, mode: WebDavConnectMode = .auto) async throws {
        let initialVault = self.vault
        let hadExistingSource = prefs.source != nil
        let hadUnsyncedLocalData = hasUnsyncedLocalData
        let ensureSameVaultState: () throws -> Vault? = { [weak self] in
            guard let self else {
                throw VaultError.Failed(code: "locked", detail: "the vault is locked")
            }
            if let initialVault {
                guard self.vault === initialVault else {
                    throw VaultError.Failed(code: "locked", detail: "the vault is locked")
                }
                return initialVault
            }
            if hadExistingSource || mode == .mergeWithCurrent || mode == .uploadCurrent {
                throw VaultError.Failed(code: "locked", detail: "the vault is locked")
            }
            return nil
        }
        _ = try ensureSameVaultState()

        let download: Download
        do {
            download = try await offMain { try webdavFetch(config: config) }
        } catch let VaultError.Failed(code, _) where code == "not-found" {
            guard let current = try ensureSameVaultState() else {
                throw VaultError.Failed(code: "not-found", detail: "\(config.remotePath) not found on the server")
            }
            let currentBytes = try await offMain { try current.serialize() }
            let verified = try await offMain { try openVault(bytes: currentBytes, password: masterPassword) }
            _ = try ensureSameVaultState()
            guard mode == .uploadCurrent else {
                throw WebDavRemoteNotFoundConfirmation(remotePath: config.remotePath)
            }
            let r = try await offMain {
                verified.setSyncState(etag: nil, pendingUpload: true)
                return try verified.syncWebdav(config: config)
            }
            _ = try ensureSameVaultState()
            try writeCache(r.vaultBytes, excludeFromBackup: true)
            try prefs.setWebdav(config)
            sourceEpoch &+= 1
            prefs.etag = r.etag
            prefs.pendingUpload = r.pendingUpload
            sync = .idle
            opened(verified)
            return
        }

        let remoteVault = try await offMain { try openVault(bytes: download.bytes, password: masterPassword) }
        _ = try ensureSameVaultState()

        if mode == .mergeWithCurrent {
            guard let current = try ensureSameVaultState() else {
                throw VaultError.Failed(code: "locked", detail: "the vault is locked")
            }
            let currentBytes = try await offMain { try current.serialize() }
            _ = try await offMain { try openVault(bytes: currentBytes, password: masterPassword) }
            let merged = try await offMain { try remoteVault.mergeFile(bytes: currentBytes) }
            let mergedBytes = try await offMain { try remoteVault.serialize() }
            let needsUpload = merged.changedLocally || merged.pendingUpload
            _ = try ensureSameVaultState()
            try writeCache(mergedBytes, excludeFromBackup: true)
            try prefs.setWebdav(config)
            sourceEpoch &+= 1
            prefs.etag = download.etag
            prefs.pendingUpload = needsUpload
            sync = .idle
            remoteVault.setSyncState(etag: download.etag, pendingUpload: needsUpload)
            opened(remoteVault)
            if needsUpload { syncInBackground() }
            return
        }

        if hadUnsyncedLocalData && mode != .replaceCurrent {
            guard let current = try ensureSameVaultState() else {
                throw VaultError.Failed(code: "locked", detail: "the vault is locked")
            }
            let currentBytes = try await offMain { try current.serialize() }
            let canMerge = (try? await offMain { try openVault(bytes: currentBytes, password: masterPassword) }) != nil
            _ = try ensureSameVaultState()
            throw WebDavExistingVaultConflict(canMerge: canMerge)
        }

        _ = try ensureSameVaultState()
        try writeCache(download.bytes, excludeFromBackup: true)
        if hadExistingSource {
            prefs.biometricEnabled = false
            Keychain.delete(.masterPassword)
        }
        try prefs.setWebdav(config)
        sourceEpoch &+= 1
        prefs.etag = download.etag
        prefs.pendingUpload = false
        sync = .idle
        remoteVault.setSyncState(etag: download.etag, pendingUpload: false)
        opened(remoteVault)
    }

    /// First run with a file from the Files app (iCloud Drive and the like).
    func setUpFile(_ url: URL, masterPassword: String) async throws {
        let initialVault = self.vault
        let hadExistingSource = prefs.source != nil
        let ensureSameVaultState: () throws -> Void = { [weak self] in
            guard let self else {
                throw VaultError.Failed(code: "locked", detail: "the vault is locked")
            }
            if let initialVault {
                guard self.vault === initialVault else {
                    throw VaultError.Failed(code: "locked", detail: "the vault is locked")
                }
            } else if hadExistingSource {
                throw VaultError.Failed(code: "locked", detail: "the vault is locked")
            } else if self.vault != nil || self.prefs.source != nil {
                throw VaultError.Failed(code: "locked", detail: "vault state changed during setup")
            }
        }
        try ensureSameVaultState()

        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let bytes = try await offMain { try VaultFile.read(url) }
        let vault = try await offMain { try openVault(bytes: bytes, password: masterPassword) }
        let bookmark = try url.bookmarkData()
        try ensureSameVaultState()
        try writeCache(bytes, excludeFromBackup: true)
        if hadExistingSource {
            prefs.biometricEnabled = false
            Keychain.delete(.masterPassword)
        }
        Keychain.delete(.webdavPassword)
        prefs.source = .file(bookmark: bookmark, name: url.lastPathComponent)
        sourceEpoch &+= 1
        prefs.etag = nil
        prefs.pendingUpload = false
        sync = .idle
        opened(vault)
    }

    /// First run creating a brand-new local vault on this device.
    func createLocalVault(name: String, masterPassword: String) async throws {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanName = trimmed.isEmpty ? "Keepveil" : trimmed
        let (vault, bytes) = try await offMain {
            let v = try createVault(name: cleanName, password: masterPassword)
            let bytes = try v.serialize()
            return (v, bytes)
        }
        try writeCache(bytes, excludeFromBackup: false)
        let fileName = cleanName.hasSuffix(".kdbx") ? cleanName : "\(cleanName).kdbx"
        Keychain.delete(.webdavPassword)
        prefs.source = .local(name: fileName)
        sourceEpoch &+= 1
        prefs.etag = nil
        prefs.pendingUpload = false
        vault.markUploaded()
        sync = .idle
        opened(vault)
    }

    #if DEBUG
    /// Seeds a local demo vault for automated App Store screenshot capture (`--appstore-demo`).
    func seedAppStoreDemo() {
        prefs.clear()
        try? FileManager.default.removeItem(at: cache)
        let vault: Vault
        do {
            vault = try createVault(name: "Keepveil", password: "DemoPassword123!")
        } catch {
            fatalError("seedAppStoreDemo createVault failed: \(error)")
        }
        let samples: [ItemInput] = [
            ItemInput(id: nil, title: "GitHub", username: "alex@paxboon.com", password: "K9!mR4#vT2xL8qP@zN6w", urls: ["https://github.com"], notes: "Main developer account", favorite: true, totp: "JBSWY3DPEHPK3PXP"),
            ItemInput(id: nil, title: "Apple Account", username: "alex@icloud.com", password: "H7@pX3!nW9kB5vQ#mR2d", urls: ["https://appleid.apple.com"], notes: "", favorite: true, totp: nil),
            ItemInput(id: nil, title: "Stripe", username: "billing@paxboon.com", password: "T4#wQ8!fM2cY6zK@pL9n", urls: ["https://dashboard.stripe.com"], notes: "", favorite: false, totp: nil),
            ItemInput(id: nil, title: "Cloudflare", username: "ops@paxboon.com", password: "D6!jN3@rB8vS4xH#kP5m", urls: ["https://dash.cloudflare.com"], notes: "", favorite: false, totp: nil),
            ItemInput(id: nil, title: "Linear", username: "alex@paxboon.com", password: "P2@gK9#tV5mR7wQ!cZ4x", urls: ["https://linear.app"], notes: "", favorite: false, totp: nil),
            ItemInput(id: nil, title: "Figma", username: "design@paxboon.com", password: "W8#bM4!qL6xT2nF@rK3p", urls: ["https://figma.com"], notes: "", favorite: false, totp: nil),
        ]
        for input in samples {
            do {
                _ = try vault.saveItem(input: input)
            } catch {
                fatalError("seedAppStoreDemo saveItem(\(input.title)) failed: \(error)")
            }
        }
        let bytes: Data
        do {
            bytes = try vault.serialize()
        } catch {
            fatalError("seedAppStoreDemo serialize failed: \(error)")
        }
        try? writeCache(bytes, excludeFromBackup: true)
        prefs.source = .local(name: "Keepveil.kdbx")
        sourceEpoch &+= 1
        prefs.etag = nil
        prefs.pendingUpload = false
        vault.markUploaded()
        sync = .idle
        opened(vault)
        NSLog("Keepveil seedAppStoreDemo OK: \(vault.items().count) items, state=\(state)")
    }
    #endif

    // MARK: - Lock / unlock

    /// Unlock from the local cache (offline), or fetch the vault first if there is none yet.
    func unlock(masterPassword: String) async throws {
        guard let source = prefs.source else { throw VaultError.Failed(code: "not-configured", detail: "no vault configured") }
        let initialSource = source
        let bytes: Data
        if let cached = try? Data(contentsOf: cache) {
            syncCacheBackupPolicy()
            bytes = cached
        } else {
            // The AutoFill extension only has the cache the app wrote into the app group.
            guard canSync else { throw VaultError.Failed(code: "open-app-first", detail: "no cached vault") }
            switch source {
            case .webdav:
                guard prefs.proUnlocked else {
                    throw VaultError.Failed(code: "pro-required", detail: "WebDAV sync requires Keepveil Pro")
                }
                guard let config = prefs.webdav else { throw VaultError.Failed(code: "not-configured", detail: "no vault configured") }
                let download = try await offMain { try webdavFetch(config: config) }
                guard prefs.source == initialSource, self.vault == nil else {
                    throw VaultError.Failed(code: "not-configured", detail: "vault state changed during unlock")
                }
                prefs.etag = download.etag
                bytes = download.bytes
            case let .file(bookmark, _):
                bytes = try await offMain { try VaultFile.read(bookmark: bookmark) }
                guard prefs.source == initialSource, self.vault == nil else {
                    throw VaultError.Failed(code: "not-configured", detail: "vault state changed during unlock")
                }
            case .local:
                throw VaultError.Failed(code: "not-found", detail: "local vault missing")
            }
            try writeCache(bytes, excludeFromBackup: !source.isLocal)
        }
        let etag = prefs.etag
        let pending = prefs.pendingUpload
        let vault = try await offMain { try openVault(bytes: bytes, password: masterPassword) }
        guard prefs.source == initialSource, self.vault == nil else {
            throw VaultError.Failed(code: "not-configured", detail: "vault state changed during unlock")
        }
        vault.setSyncState(etag: etag, pendingUpload: pending)
        opened(vault)
        syncInBackground()
    }

    private func opened(_ vault: Vault) {
        suppressAutoBiometric = false
        if canSync && prefs.firstUsedAt == nil { prefs.firstUsedAt = Date() }
        state = .unlocked(vault)
        revision += 1
        syncCredentialIdentities()
    }

    func syncCredentialIdentities() {
        guard publishesIdentities else { return }
        if prefs.proUnlocked, let vault {
            CredentialIdentities.publish(from: vault)
        } else {
            CredentialIdentities.removeAll()
        }
    }

    func handleProStateChanged(_ isPro: Bool) {
        syncCredentialIdentities()
        if !isWebDav {
            if sync == .proRequired { sync = .idle }
            return
        }
        guard isUnlocked else { return }
        if isPro {
            syncInBackground()
        } else {
            sync = .proRequired
        }
    }

    func recordPositiveAction(
        now: Date = Date(),
        currentVersion: String = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.1.0"
    ) {
        guard canSync else { return }
        if case .failed = sync { return }
        if sync == .proRequired { return }
        if prefs.firstUsedAt == nil { prefs.firstUsedAt = now }
        prefs.positiveActionCount += 1
        if prefs.shouldPromptReview(now: now, currentVersion: currentVersion) {
            prefs.markReviewPrompted(now: now, currentVersion: currentVersion)
            reviewPromptNonce += 1
        }
    }

    /// Drops the decrypted vault (the Rust object is freed with the last Swift reference).
    func lock(manual: Bool = false) {
        guard isUnlocked else { return }
        suppressAutoBiometric = manual
        state = .locked
    }

    /// Returns whether the most recent lock was manual, and resets the flag.
    func consumeSuppressAutoBiometric() -> Bool {
        let suppressed = suppressAutoBiometric
        suppressAutoBiometric = false
        return suppressed
    }

    /// Forget the vault on this device; the server copy / the file is untouched.
    func signOut() {
        lock()
        suppressAutoBiometric = false
        syncRequested = false
        sync = .idle
        try? FileManager.default.removeItem(at: cache)
        prefs.clear()
        sourceEpoch &+= 1
        if publishesIdentities { CredentialIdentities.removeAll() }
        state = .notConfigured
    }

    // MARK: - Settings

    func setAutoLockMinutes(_ minutes: Int) {
        prefs.autoLockMinutes = minutes
        objectWillChange.send()
    }

    func saveBiometricPassword(_ masterPassword: String) throws {
        try Keychain.set(Data(masterPassword.utf8), .masterPassword, biometric: true)
        prefs.biometricEnabled = true
        objectWillChange.send()
    }

    /// Verifies the master password against the current encrypted cache before sealing it behind biometrics.
    func enableBiometric(masterPassword: String) async throws {
        let bytes: Data
        if let cached = try? Data(contentsOf: cache) {
            bytes = cached
        } else {
            bytes = try await serializeCurrentVault()
        }
        _ = try await offMain { try openVault(bytes: bytes, password: masterPassword) }
        try saveBiometricPassword(masterPassword)
    }

    func disableBiometric() {
        prefs.biometricEnabled = false
        Keychain.delete(.masterPassword)
        objectWillChange.send()
    }

    func serializeCurrentVault() async throws -> Data {
        guard let vault else { throw VaultError.Failed(code: "locked", detail: "the vault is locked") }
        return try await offMain { try vault.serialize() }
    }

    /// Switches sync to a newly exported `.kdbx` file (for example in iCloud Drive / Files).
    /// Merges the current in-memory vault with the exported file so background sync updates that
    /// landed while the system picker was open are never overwritten.
    func switchToExportedFile(_ url: URL) async throws {
        guard let initialVault = vault else { throw VaultError.Failed(code: "locked", detail: "the vault is locked") }
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let bookmark = try url.bookmarkData()
        let finalBytes = try await offMain { () -> Data in
            let onDisk = try VaultFile.read(url)
            let merged = try initialVault.mergeFile(bytes: onDisk)
            let serialized = try initialVault.serialize()
            if merged.changedLocally || merged.pendingUpload {
                try VaultFile.write(serialized, to: url)
            }
            initialVault.markUploaded()
            return serialized
        }
        guard self.vault === initialVault else {
            throw VaultError.Failed(code: "locked", detail: "the vault is locked")
        }
        try writeCache(finalBytes, excludeFromBackup: true)
        Keychain.delete(.webdavPassword)
        prefs.source = .file(bookmark: bookmark, name: url.lastPathComponent)
        sourceEpoch &+= 1
        prefs.etag = nil
        prefs.pendingUpload = false
        initialVault.setSyncState(etag: nil, pendingUpload: false)
        sync = .idle
        revision += 1
        syncCredentialIdentities()
        objectWillChange.send()
    }

    // MARK: - Edits

    func saveItem(_ input: ItemInput) async throws -> String {
        let id = try await change { try $0.saveItem(input: input) }
        recordPositiveAction()
        return id
    }

    func trashItem(_ id: String) async throws {
        try await change { try $0.trashItem(id: id) }
    }

    func restoreItem(_ id: String) async throws {
        try await change { try $0.restoreItem(id: id) }
    }

    func purgeItem(_ id: String) async throws {
        try await change { try $0.purgeItem(id: id) }
    }

    private func change<T>(_ edit: @escaping (Vault) throws -> T) async throws -> T {
        guard let vault else { throw VaultError.Failed(code: "locked", detail: "the vault is locked") }
        let initialEpoch = sourceEpoch
        #if DEBUG
        let offMainHook = debugChangeOffMainHook
        #endif
        let (out, bytes) = try await offMain { () -> (T, Data) in
            let out = try edit(vault)
            let bytes = try vault.serialize()
            #if DEBUG
            offMainHook?()
            #endif
            return (out, bytes)
        }
        let sameOpenVault = self.vault === vault
        let lockedWithoutSwitch = self.vault == nil && prefs.source != nil && sourceEpoch == initialEpoch
        guard sameOpenVault || lockedWithoutSwitch else {
            throw VaultError.Failed(code: "locked", detail: "vault changed or signed out")
        }
        prefs.pendingUpload = true
        try writeCache(bytes, excludeFromBackup: !(prefs.source?.isLocal == true))
        revision += 1
        if sameOpenVault {
            syncCredentialIdentities()
            syncInBackground()
        }
        return out
    }

    // MARK: - Sync

    func syncInBackground() {
        Task { await syncNow() }
    }

    /// Pull and push (WebDAV) or merge with the file on disk. The vault stays usable meanwhile:
    /// the Rust core only locks it to snapshot and merge, never while waiting on the network.
    func syncNow() async {
        guard canSync, let vault, let source = prefs.source else { return }
        if source.isLocal {
            prefs.pendingUpload = false
            sync = .idle
            return
        }
        if case .webdav = source, !prefs.proUnlocked {
            sync = .proRequired
            return
        }
        if syncing {
            syncRequested = true
            return
        }
        let startEpoch = sourceEpoch
        syncing = true
        sync = .syncing
        do {
            switch source {
            case .webdav:
                guard prefs.proUnlocked else {
                    throw VaultError.Failed(code: "pro-required", detail: "WebDAV sync requires Keepveil Pro")
                }
                guard let config = prefs.webdav else { throw VaultError.Failed(code: "not-configured", detail: "no vault configured") }
                let r = try await offMain { try vault.syncWebdav(config: config) }
                if self.vault === vault && sourceEpoch == startEpoch { // not locked or switched meanwhile
                    try writeCache(r.vaultBytes, excludeFromBackup: true)
                    prefs.etag = r.etag
                    prefs.pendingUpload = r.pendingUpload
                    if r.changedLocally { revision += 1 }
                }
            case let .file(bookmark, _):
                let r = try await offMain { try VaultFile.sync(vault, bookmark: bookmark) }
                if self.vault === vault && sourceEpoch == startEpoch {
                    if let refreshed = r.refreshedBookmark { prefs.updateFileBookmark(refreshed) }
                    if let bytes = r.cacheBytes { try writeCache(bytes, excludeFromBackup: true) }
                    prefs.pendingUpload = vault.pendingUpload()
                    if r.changedLocally { revision += 1 }
                }
            case .local:
                break
            }
            if self.vault === vault && sourceEpoch == startEpoch {
                syncCredentialIdentities()
                sync = .idle
            }
        } catch {
            if self.vault === vault && sourceEpoch == startEpoch {
                prefs.pendingUpload = vault.pendingUpload()
                sync = .failed(error.vaultMessage)
            }
        }
        syncing = false
        if syncRequested {
            syncRequested = false
            if self.vault != nil && prefs.source != nil {
                await syncNow()
            }
        }
    }

    private func writeCache(_ bytes: Data, excludeFromBackup: Bool) throws {
        // Readable after the first unlock of the device, so a sync finishing while the screen
        // is locked can still land. The vault stays encrypted with the master password anyway.
        try bytes.write(to: cache, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        // Only exclude synced caches (WebDAV / iCloud Drive / Files) from device backups.
        // Local-only vaults MUST stay included so users don't permanently lose their vault.
        var url = cache
        var values = URLResourceValues()
        values.isExcludedFromBackup = excludeFromBackup
        try? url.setResourceValues(values)
    }

    private func syncCacheBackupPolicy() {
        guard let source = prefs.source,
              FileManager.default.fileExists(atPath: cache.path) else { return }
        var url = cache
        var values = URLResourceValues()
        values.isExcludedFromBackup = !source.isLocal
        try? url.setResourceValues(values)
    }
}

/// The .kdbx the user picked in the Files app: coordinated reads and writes through its
/// security-scoped bookmark, so iCloud Drive and other providers see every change.
enum VaultFile {
    struct SyncOutcome {
        var changedLocally: Bool
        /// Bytes to keep as the local cache when the vault changed.
        var cacheBytes: Data?
        var refreshedBookmark: Data?
    }

    static func read(_ url: URL) throws -> Data {
        var coordinationError: NSError?
        var result: Result<Data, Error> = .failure(CocoaError(.fileReadUnknown))
        NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: &coordinationError) { u in
            result = Result { try Data(contentsOf: u) }
        }
        if let coordinationError { throw coordinationError }
        return try result.get()
    }

    static func write(_ data: Data, to url: URL) throws {
        var coordinationError: NSError?
        var result: Result<Void, Error> = .success(())
        NSFileCoordinator().coordinate(writingItemAt: url, options: .forReplacing, error: &coordinationError) { u in
            result = Result { try data.write(to: u, options: .atomic) }
        }
        if let coordinationError { throw coordinationError }
        try result.get()
    }

    /// The file's URL, plus a fresh bookmark when iOS says the stored one went stale.
    static func resolve(_ bookmark: Data) throws -> (url: URL, refreshed: Data?) {
        var stale = false
        let url = try URL(resolvingBookmarkData: bookmark, options: [], relativeTo: nil, bookmarkDataIsStale: &stale)
        let refreshed = stale ? try? url.bookmarkData() : nil
        return (url, refreshed)
    }

    static func read(bookmark: Data) throws -> Data {
        let (url, _) = try resolve(bookmark)
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        return try read(url)
    }

    /// Merge the file on disk into the open vault and, when the vault has changes the file
    /// lacks, write it back (atomically, through the file coordinator).
    static func sync(_ vault: Vault, bookmark: Data) throws -> SyncOutcome {
        let (url, refreshed) = try resolve(bookmark)
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let onDisk = try read(url)
        let merged = try vault.mergeFile(bytes: onDisk)
        var outcome = SyncOutcome(changedLocally: merged.changedLocally, cacheBytes: nil, refreshedBookmark: refreshed)
        if merged.pendingUpload {
            let bytes = try vault.serialize()
            // Edits made while the write is in flight set the flag again.
            vault.markUploaded()
            do {
                try write(bytes, to: url)
            } catch {
                vault.setSyncState(etag: nil, pendingUpload: true)
                throw error
            }
            outcome.cacheBytes = bytes
        } else if merged.changedLocally {
            outcome.cacheBytes = try vault.serialize()
        }
        return outcome
    }
}

/// Logins in the system credential store, so Safari and apps suggest them in the QuickType
/// bar; the AutoFill extension gets the record id back and looks the password up itself.
enum CredentialIdentities {
    static func publish(from vault: Vault) {
        let logins = vault.loginIdentities()
        let store = ASCredentialIdentityStore.shared
        store.getState { state in
            guard state.isEnabled else { return }
            var identities: [any ASCredentialIdentity] = []
            for login in logins {
                for raw in login.urls {
                    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty else { continue }
                    let normalized = trimmed.contains("://") ? trimmed : "https://\(trimmed)"
                    guard let url = URL(string: normalized),
                          let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http",
                          let host = url.host, !host.isEmpty else { continue }
                    let service = ASCredentialServiceIdentifier(identifier: host, type: .domain)
                    identities.append(ASPasswordCredentialIdentity(serviceIdentifier: service, user: login.username, recordIdentifier: login.id))
                }
            }
            store.replaceCredentialIdentities(identities) { _, _ in }
        }
    }

    static func removeAll() {
        ASCredentialIdentityStore.shared.removeAllCredentialIdentities { _, _ in }
    }
}

extension Error {
    /// Short user-facing text for errors from the Rust core and the keychain.
    var vaultMessage: String {
        if let e = self as? VaultError {
            switch e {
            case let .Failed(code, detail):
                switch code {
                case "invalid-key": return L("err_wrong_password")
                case "webdav-auth": return L("err_webdav_auth")
                case "not-found": return L("err_not_found")
                case "open-app-first": return L("open_app_first_body")
                case "pro-required": return L("err_webdav_pro_required")
                default: return detail
                }
            }
        }
        if let k = self as? Keychain.Failure {
            switch k {
            case .cancelled: return ""
            case .notFound: return L("biometric_invalidated")
            case .authFailed: return L("biometric_failed")
            case let .status(s): return "Keychain error \(s)"
            }
        }
        return localizedDescription
    }
}

/// Localized string by key (`Shared/Resources/*.lproj/Localizable.strings`).
func L(_ key: String) -> String {
    NSLocalizedString(key, comment: "")
}

func L(_ key: String, _ args: CVarArg...) -> String {
    String(format: NSLocalizedString(key, comment: ""), arguments: args)
}
