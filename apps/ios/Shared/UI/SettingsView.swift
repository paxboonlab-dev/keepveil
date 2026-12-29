import SwiftUI
import UniformTypeIdentifiers

/// Minimal `FileDocument` wrapper for exporting the encrypted `.kdbx` vault bytes.
struct KdbxDocument: FileDocument {
    static var readableContentTypes: [UTType] { [.data] }
    var data: Data

    init(data: Data = Data()) {
        self.data = data
    }

    init(configuration: ReadConfiguration) throws {
        data = configuration.file.regularFileContents ?? Data()
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

private struct ImportedFile: Identifiable {
    let id = UUID()
    let url: URL
}

/// Vault settings: sync source & migration to iCloud Drive / Files, WebDAV setup, biometrics,
/// auto-lock, and switching to another vault.
struct SettingsView: View {
    @Environment(\.palette) private var p
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var store: VaultStore
    @EnvironmentObject private var entitlements: EntitlementStore
    @EnvironmentObject private var toaster: Toaster
    let vault: Vault

    @State private var exporting = false
    @State private var exportDoc = KdbxDocument()
    @State private var preparingExport = false
    @State private var importingFile = false
    @State private var pendingImportFile: ImportedFile?
    @State private var showWebDavSetup = false
    @State private var showEnableBiometric = false
    @State private var paywallFeature: ProFeature?
    @State private var confirmSignOut = false
    @State private var confirmReplaceLocal = false
    @State private var trashedCount = 0
    @State private var error: String?

    private func openPaywall(for feature: ProFeature) {
        entitlements.preparePaywall()
        paywallFeature = feature
    }

    private var isLocal: Bool { store.prefs.source?.isLocal == true }

    private var defaultFilename: String {
        let name = vault.name().trimmingCharacters(in: .whitespacesAndNewlines)
        let base = name.isEmpty ? "Keepveil" : name
        return base.hasSuffix(".kdbx") ? base : "\(base).kdbx"
    }

    private var sourceIcon: String {
        switch store.prefs.source {
        case .file: return "icloud"
        case .webdav: return "externaldrive.connected.to.line.below"
        case .local, nil: return "iphone"
        }
    }

    private var sourceTitle: String {
        switch store.prefs.source {
        case .file: return L("source_icloud")
        case .webdav: return L("source_webdav")
        case .local, nil: return L("source_local")
        }
    }

    private var sourceDetail: String? {
        switch store.prefs.source {
        case let .file(_, name):
            return name
        case let .webdav(url, _, remotePath):
            if let host = URL(string: url)?.host, !host.isEmpty {
                return "\(host)\(remotePath)"
            }
            return remotePath
        case let .local(name):
            return name
        case nil:
            return nil
        }
    }

    private var webDavInitials: (url: String?, user: String?, path: String?) {
        if case let .webdav(url, username, remotePath) = store.prefs.source {
            return (url, username, remotePath)
        }
        return (nil, nil, nil)
    }

    private var versionText: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "1.2.0"
        let build = info?["CFBundleVersion"] as? String ?? "11"
        return L("settings_version", short, build)
    }

    var body: some View {
        NavigationStack {
            List {
                proSection
                syncSection
                securitySection
                aboutSection
                #if DEBUG
                if !ProcessInfo.processInfo.arguments.contains("--appstore-demo")
                    && !ProcessInfo.processInfo.arguments.contains("--paywall-screenshot")
                    && !ProcessInfo.processInfo.arguments.contains("--uitesting-reset") {
                    debugStoreKitSection
                }
                #endif
                accountSection
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(p.bg)
            .navigationTitle(L("settings"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(L("done")) { dismiss() }
                }
            }
        }
        .fileExporter(
            isPresented: $exporting,
            document: exportDoc,
            contentType: .data,
            defaultFilename: defaultFilename
        ) { result in
            switch result {
            case let .success(url):
                Task {
                    do {
                        try await store.switchToExportedFile(url)
                        error = nil
                        toaster.show(L("settings_switched_icloud"))
                    } catch {
                        self.error = error.vaultMessage
                    }
                }
            case let .failure(err):
                if (err as? CocoaError)?.code != .userCancelled {
                    error = err.vaultMessage
                }
            }
        }
        .fileImporter(isPresented: $importingFile, allowedContentTypes: [.data]) { result in
            switch result {
            case let .success(url):
                pendingImportFile = ImportedFile(url: url)
            case let .failure(err):
                if (err as? CocoaError)?.code != .userCancelled {
                    error = err.vaultMessage
                }
            }
        }
        .sheet(item: $pendingImportFile) { item in
            FileSetupView(
                url: item.url,
                dismissLabel: L("cancel"),
                onBack: { pendingImportFile = nil },
                onSuccess: {
                    pendingImportFile = nil
                    dismiss()
                }
            )
            .environmentObject(store)
        }
        .sheet(isPresented: $showWebDavSetup) {
            let initials = webDavInitials
            WebDavSetupView(
                initialURL: initials.url,
                initialUser: initials.user,
                initialPath: initials.path,
                dismissLabel: L("cancel"),
                onBack: { showWebDavSetup = false },
                onSuccess: {
                    showWebDavSetup = false
                    dismiss()
                }
            )
            .environmentObject(store)
        }
        .sheet(isPresented: $showEnableBiometric) {
            if let bioName = Biometrics.name {
                EnableBiometricSheet(biometricName: bioName)
                    .environmentObject(store)
            }
        }
        .sheet(item: $paywallFeature) { feature in
            Themed {
                ProPaywallView(highlighted: feature)
            }
            .environmentObject(entitlements)
        }
        .confirmationDialog(
            L(isLocal ? "sign_out_confirm_local" : "sign_out_confirm"),
            isPresented: $confirmSignOut,
            titleVisibility: .visible
        ) {
            if isLocal {
                Button(L("settings_save_icloud")) {
                    prepareExport()
                }
            }
            Button(L(isLocal ? "sign_out_delete_local" : "sign_out"), role: .destructive) {
                dismiss()
                store.signOut()
            }
            Button(L("cancel"), role: .cancel) {}
        }
        .confirmationDialog(
            L("replace_local_confirm"),
            isPresented: $confirmReplaceLocal,
            titleVisibility: .visible
        ) {
            Button(L("settings_save_icloud")) {
                prepareExport()
            }
            Button(L("replace_local_continue"), role: .destructive) {
                importingFile = true
            }
            Button(L("cancel"), role: .cancel) {}
        }
        .onChange(of: store.revision, initial: true) { _, _ in
            trashedCount = vault.trashedItems().count
        }
    }

    private var proSection: some View {
        Section {
            if entitlements.isPro {
                HStack(spacing: 12) {
                    Image(systemName: "checkmark.seal.fill")
                        .font(.system(size: 18))
                        .foregroundStyle(p.success)
                        .frame(width: 28)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L("pro_title"))
                            .font(.body.weight(.medium))
                            .foregroundStyle(p.text)
                        Text(entitlements.isLegacyBuyer ? L("pro_legacy_badge") : L("pro_unlocked"))
                            .font(.caption)
                            .foregroundStyle(p.muted)
                    }
                }
                .surfaceRow(p)
            } else {
                Button {
                    openPaywall(for: .general)
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "sparkles")
                            .font(.system(size: 17))
                            .foregroundStyle(p.accent)
                            .frame(width: 28)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(L("pro_unlock"))
                                .font(.body.weight(.medium))
                                .foregroundStyle(p.text)
                            Text(L("pro_settings_subtitle"))
                                .font(.caption)
                                .foregroundStyle(p.muted)
                        }
                        Spacer()
                        if let price = entitlements.product?.displayPrice {
                            Text(price)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(p.accent)
                        }
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(p.faint)
                    }
                }
                .accessibilityIdentifier("settings-unlock-pro")
                .surfaceRow(p)

                Button {
                    Task { await entitlements.restore() }
                } label: {
                    HStack {
                        Label(L("pro_restore"), systemImage: "arrow.clockwise")
                            .foregroundStyle(p.text)
                        Spacer()
                        if entitlements.restoring {
                            ProgressView().controlSize(.small)
                        }
                    }
                }
                .disabled(entitlements.restoring || entitlements.purchasing)
                .surfaceRow(p)

                if let msg = entitlements.statusMessage ?? entitlements.errorMessage, !msg.isEmpty {
                    Text(msg)
                        .font(.footnote)
                        .foregroundStyle(entitlements.errorMessage != nil ? p.danger : p.muted)
                        .surfaceRow(p)
                }
            }
        } header: {
            Text(L("pro_title"))
        }
    }

    private var syncSection: some View {
        Section {
            HStack(spacing: 12) {
                Image(systemName: sourceIcon)
                    .font(.system(size: 18))
                    .foregroundStyle(p.accent)
                    .frame(width: 28)
                VStack(alignment: .leading, spacing: 2) {
                    Text(sourceTitle)
                        .font(.body)
                        .foregroundStyle(p.text)
                    if let detail = sourceDetail, !detail.isEmpty {
                        Text(detail)
                            .font(.caption)
                            .foregroundStyle(p.muted)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
            }
            .surfaceRow(p)

            if !isLocal {
                let webdavPaused = store.isWebDav && !entitlements.isPro
                HStack {
                    SyncLine(status: webdavPaused ? .proRequired : store.sync, isLocal: false)
                    Spacer()
                    if webdavPaused {
                        Button(L("pro_unlock_short")) {
                            openPaywall(for: .webdav)
                        }
                        .font(.subheadline.weight(.semibold))
                    } else {
                        Button(L("sync_now")) { store.syncInBackground() }
                            .font(.subheadline)
                            .disabled(store.sync == .syncing)
                    }
                }
                .surfaceRow(p)
            }

            Button {
                prepareExport()
            } label: {
                HStack {
                    Label(L("settings_save_icloud"), systemImage: "icloud.and.arrow.up")
                        .foregroundStyle(p.text)
                    Spacer()
                    if preparingExport {
                        ProgressView().controlSize(.small)
                    }
                }
            }
            .disabled(preparingExport)
            .accessibilityIdentifier("settings-save-icloud")
            .surfaceRow(p)

            Button {
                error = nil
                if store.hasUnsyncedLocalData {
                    confirmReplaceLocal = true
                } else {
                    importingFile = true
                }
            } label: {
                Label(L("settings_open_icloud"), systemImage: "folder")
                    .foregroundStyle(p.text)
            }
            .accessibilityIdentifier("settings-open-icloud")
            .surfaceRow(p)

            Button {
                error = nil
                if entitlements.isPro {
                    showWebDavSetup = true
                } else {
                    openPaywall(for: .webdav)
                }
            } label: {
                HStack {
                    Label(L("settings_setup_webdav"), systemImage: "externaldrive.connected.to.line.below")
                        .foregroundStyle(p.text)
                    Spacer()
                    if !entitlements.isPro {
                        ProBadge()
                    }
                }
            }
            .surfaceRow(p)

            NavigationLink {
                TrashView(vault: vault)
            } label: {
                HStack {
                    Label(L("trash_bin"), systemImage: "trash")
                        .foregroundStyle(p.text)
                    Spacer()
                    if trashedCount > 0 {
                        Text("\(trashedCount)")
                            .font(.subheadline)
                            .foregroundStyle(p.muted)
                    }
                }
            }
            .accessibilityIdentifier("settings-trash")
            .surfaceRow(p)

            if let error, !error.isEmpty {
                ErrorText(text: error)
                    .surfaceRow(p)
            }
        } header: {
            Text(L("settings_sync"))
        } footer: {
            Text(L("settings_save_icloud_hint"))
                .font(.footnote)
                .foregroundStyle(p.muted)
        }
    }

    private var securitySection: some View {
        Section {
            if let bioName = Biometrics.name {
                Toggle(isOn: Binding(
                    get: { store.prefs.biometricEnabled },
                    set: { enabled in
                        if enabled {
                            showEnableBiometric = true
                        } else {
                            store.disableBiometric()
                        }
                    }
                )) {
                    Label(L("biometric_enable_title", bioName), systemImage: bioName == "Touch ID" ? "touchid" : "faceid")
                        .foregroundStyle(p.text)
                }
                .surfaceRow(p)
            }

            Picker(
                L("auto_lock"),
                selection: Binding(
                    get: { store.prefs.autoLockMinutes },
                    set: { store.setAutoLockMinutes($0) }
                )
            ) {
                Text(L("auto_lock_immediately")).tag(0)
                Text(L("auto_lock_minutes", 1)).tag(1)
                Text(L("auto_lock_minutes", 5)).tag(5)
                Text(L("auto_lock_minutes", 15)).tag(15)
                Text(L("auto_lock_minutes", 60)).tag(60)
                Text(L("auto_lock_never")).tag(-1)
            }
            .surfaceRow(p)
        } header: {
            Text(L("settings_security"))
        }
    }

    private var aboutSection: some View {
        Section {
            Link(destination: ReviewPrompt.appStoreReviewURL) {
                HStack {
                    Label(L("settings_rate_app"), systemImage: "star")
                        .foregroundStyle(p.text)
                    Spacer()
                    Image(systemName: "arrow.up.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(p.faint)
                }
            }
            .accessibilityIdentifier("settings-rate-app")
            .surfaceRow(p)

            Link(destination: ReviewPrompt.supportURL) {
                HStack {
                    Label(L("settings_support"), systemImage: "questionmark.circle")
                        .foregroundStyle(p.text)
                    Spacer()
                    Image(systemName: "arrow.up.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(p.faint)
                }
            }
            .accessibilityIdentifier("settings-support")
            .surfaceRow(p)
        } header: {
            Text(L("settings_about"))
        }
    }

    #if DEBUG
    private var debugStoreKitSection: some View {
        Section {
            HStack {
                Text("当前状态")
                    .font(.subheadline)
                    .foregroundStyle(p.muted)
                Spacer()
                let sourceText = entitlements.prefs.proSource ?? "none"
                let simText = entitlements.debugSimulatingRevoked ? " · 模拟退款" : ""
                Text("\(entitlements.isPro ? "Pro" : "Free") (\(sourceText))\(simText)")
                    .font(.subheadline.monospaced())
                    .foregroundStyle(entitlements.isPro ? p.success : p.warning)
            }
            .surfaceRow(p)

            if entitlements.isPro {
                Button {
                    entitlements.debugSimulateRevoked()
                    toaster.show("已切换为模拟退款状态")
                } label: {
                    Label("模拟退款 / 撤销 Pro", systemImage: "arrow.uturn.backward.circle")
                        .foregroundStyle(p.warning)
                }
                .surfaceRow(p)
            } else {
                Button {
                    entitlements.debugForceUnlockPro()
                    toaster.show("已模拟解锁 Pro")
                } label: {
                    Label("模拟解锁 Pro", systemImage: "checkmark.seal")
                        .foregroundStyle(p.accent)
                }
                .surfaceRow(p)
            }

            Button {
                Task { await entitlements.restore() }
            } label: {
                HStack {
                    Label("强制同步 App Store (AppStore.sync)", systemImage: "arrow.triangle.2.circlepath")
                        .foregroundStyle(p.text)
                    Spacer()
                    if entitlements.restoring {
                        ProgressView().controlSize(.small)
                    }
                }
            }
            .disabled(entitlements.restoring || entitlements.purchasing)
            .surfaceRow(p)
        } header: {
            Text("Debug · StoreKit")
        } footer: {
            Text("仅 Debug 包可见，Release 正式打包会自动移除。模拟退款后会保持未解锁状态，直到点恢复购买或同步 App Store。")
                .font(.footnote)
                .foregroundStyle(p.muted)
        }
    }
    #endif

    private var accountSection: some View {
        Section {
            Button(role: .destructive) {
                confirmSignOut = true
            } label: {
                Label(L("sign_out"), systemImage: "rectangle.portrait.and.arrow.right")
            }
            .accessibilityIdentifier("settings-sign-out")
            .surfaceRow(p)
        } footer: {
            Text(versionText)
                .font(.footnote)
                .foregroundStyle(p.faint)
                .frame(maxWidth: .infinity, alignment: .center)
                .padding(.top, 8)
        }
    }

    private func prepareExport() {
        guard !preparingExport else { return }
        preparingExport = true
        error = nil
        Task {
            do {
                let bytes = try await store.serializeCurrentVault()
                exportDoc = KdbxDocument(data: bytes)
                exporting = true
            } catch {
                self.error = error.vaultMessage
            }
            preparingExport = false
        }
    }
}

private struct EnableBiometricSheet: View {
    @Environment(\.palette) private var p
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var store: VaultStore
    let biometricName: String

    @State private var password = ""
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        NavigationStack {
            AuthShell(
                title: L("biometric_enable_title", biometricName),
                subtitle: L("settings_biometric_prompt", biometricName)
            ) {
                FilledField(label: L("master_password"), text: $password, placeholder: L("placeholder_master_password"), secret: true, submitLabel: .go) {
                    enable()
                }
                ErrorText(text: error)
                PrimaryButton(title: L("biometric_enable"), enabled: !password.isEmpty, busy: busy) {
                    enable()
                }
            } footer: {
                EmptyView()
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L("cancel")) { dismiss() }
                }
            }
        }
    }

    private func enable() {
        guard !busy, !password.isEmpty else { return }
        busy = true
        error = nil
        Task {
            do {
                try await store.enableBiometric(masterPassword: password)
                dismiss()
            } catch {
                self.error = error.vaultMessage
            }
            busy = false
        }
    }
}

struct TrashView: View {
    @Environment(\.palette) private var p
    @EnvironmentObject private var store: VaultStore
    @EnvironmentObject private var toaster: Toaster
    let vault: Vault

    @State private var items: [ItemSummary] = []
    @State private var confirmPurge: ItemSummary?
    @State private var error: String?

    var body: some View {
        List {
            if let error, !error.isEmpty {
                Section {
                    ErrorText(text: error)
                        .listRowBackground(Color.clear)
                }
            }

            if items.isEmpty {
                Section {
                    Text(L("trash_empty"))
                        .font(.callout)
                        .foregroundStyle(p.muted)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.vertical, 32)
                        .accessibilityIdentifier("trash-empty")
                        .listRowBackground(Color.clear)
                }
            } else {
                Section {
                    ForEach(items) { item in
                        HStack(spacing: 8) {
                            ItemRow(item: item)
                            IconAction(icon: "arrow.uturn.backward", label: L("restore"), tint: p.accent) {
                                restore(item)
                            }
                            .accessibilityIdentifier("trash-restore")
                            IconAction(icon: "trash", label: L("delete_permanently"), tint: p.danger) {
                                confirmPurge = item
                            }
                            .accessibilityIdentifier("trash-purge")
                        }
                        .surfaceRow(p)
                        .listRowInsets(EdgeInsets(top: 9, leading: 14, bottom: 9, trailing: 10))
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            Button(L("delete_permanently"), role: .destructive) {
                                confirmPurge = item
                            }
                            Button(L("restore")) {
                                restore(item)
                            }
                            .tint(p.accent)
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .background(p.bg)
        .navigationTitle(L("trash_bin"))
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: store.revision, initial: true) { _, _ in
            items = vault.trashedItems()
        }
        .alert(
            L("delete_permanently"),
            isPresented: Binding(get: { confirmPurge != nil }, set: { if !$0 { confirmPurge = nil } }),
            presenting: confirmPurge
        ) { item in
            Button(L("delete_permanently"), role: .destructive) {
                confirmPurge = nil
                purge(item)
            }
            Button(L("cancel"), role: .cancel) {
                confirmPurge = nil
            }
        } message: { _ in
            Text(L("delete_permanently_confirm"))
        }
    }

    private func restore(_ item: ItemSummary) {
        error = nil
        Task {
            do {
                try await store.restoreItem(item.id)
                toaster.show(L("restored"))
            } catch {
                self.error = error.vaultMessage
            }
        }
    }

    private func purge(_ item: ItemSummary) {
        error = nil
        Task {
            do {
                try await store.purgeItem(item.id)
                toaster.show(L("deleted_permanently"))
            } catch {
                self.error = error.vaultMessage
            }
        }
    }
}
