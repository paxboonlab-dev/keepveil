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
    @EnvironmentObject private var toaster: Toaster
    let vault: Vault

    @State private var exporting = false
    @State private var exportDoc = KdbxDocument()
    @State private var preparingExport = false
    @State private var importingFile = false
    @State private var pendingImportFile: ImportedFile?
    @State private var showWebDavSetup = false
    @State private var showEnableBiometric = false
    @State private var confirmSignOut = false
    @State private var error: String?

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
        let short = info?["CFBundleShortVersionString"] as? String ?? "1.0.0"
        let build = info?["CFBundleVersion"] as? String ?? "1"
        return L("settings_version", short, build)
    }

    var body: some View {
        NavigationStack {
            List {
                syncSection
                securitySection
                aboutSection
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
        .confirmationDialog(L("sign_out_confirm"), isPresented: $confirmSignOut, titleVisibility: .visible) {
            Button(L("sign_out"), role: .destructive) {
                dismiss()
                store.signOut()
            }
            Button(L("cancel"), role: .cancel) {}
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
                HStack {
                    SyncLine(status: store.sync, isLocal: false)
                    Spacer()
                    Button(L("sync_now")) { store.syncInBackground() }
                        .font(.subheadline)
                        .disabled(store.sync == .syncing)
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
                importingFile = true
            } label: {
                Label(L("settings_open_icloud"), systemImage: "folder")
                    .foregroundStyle(p.text)
            }
            .surfaceRow(p)

            Button {
                error = nil
                showWebDavSetup = true
            } label: {
                Label(L("settings_setup_webdav"), systemImage: "externaldrive.connected.to.line.below")
                    .foregroundStyle(p.text)
            }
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

    private var accountSection: some View {
        Section {
            Button(role: .destructive) {
                confirmSignOut = true
            } label: {
                Label(L("sign_out"), systemImage: "rectangle.portrait.and.arrow.right")
            }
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
                FilledField(label: L("master_password"), text: $password, secret: true, submitLabel: .go) {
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
