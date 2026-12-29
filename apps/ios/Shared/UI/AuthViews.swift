import SwiftUI
import UniformTypeIdentifiers

/// Setup → unlock → `unlocked`, with the Face ID offer after a password unlock.
struct AuthFlow<Unlocked: View>: View {
    @EnvironmentObject private var store: VaultStore
    /// The AutoFill extension cannot set a vault up (no file picker, no first download).
    var allowSetup = true
    /// Disabled during QuickType direct fill, where the extension closes immediately on unlock.
    var offerBiometric = true
    @ViewBuilder let unlocked: (Vault) -> Unlocked
    // Lives here, not in UnlockView: the offer appears after the switch to the unlocked screen.
    @State private var biometricOffer: String?

    var body: some View {
        Group {
            switch store.state {
            case .notConfigured:
                if allowSetup { SetupView() } else { OpenAppFirst() }
            case .locked:
                UnlockView { if offerBiometric { biometricOffer = $0 } }
            case let .unlocked(vault):
                unlocked(vault).id(ObjectIdentifier(vault))
            }
        }
        .alert(L("biometric_enable_title", Biometrics.name ?? ""), isPresented: Binding(get: { biometricOffer != nil }, set: { if !$0 { biometricOffer = nil } })) {
            Button(L("biometric_enable")) {
                if let password = biometricOffer {
                    _ = try? store.saveBiometricPassword(password)
                }
                biometricOffer = nil
            }
            Button(L("not_now"), role: .cancel) { biometricOffer = nil }
        } message: {
            Text(L("biometric_enable_body", Biometrics.name ?? ""))
        }
    }
}

/// Logo and heading above a floating card, quiet actions below (desktop AuthShell).
struct AuthShell<Content: View, Footer: View>: View {
    @Environment(\.palette) private var p
    let title: String
    var subtitle: String? = nil
    var showCard = true
    @ViewBuilder let content: () -> Content
    @ViewBuilder let footer: () -> Footer

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                VaultLogo(size: 64).padding(.top, 56)
                Text(title).font(.title2.weight(.semibold)).foregroundStyle(p.text).multilineTextAlignment(.center).padding(.top, 20)
                if let subtitle {
                    Text(subtitle).font(.callout).foregroundStyle(p.muted).multilineTextAlignment(.center).frame(maxWidth: 340).padding(.top, 6)
                }
                if showCard {
                    VStack(spacing: 16, content: content)
                        .padding(20)
                        .frame(maxWidth: 440)
                        .background(p.surface, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                        .shadow(color: p.dark ? .clear : p.text.opacity(0.12), radius: 18, y: 8)
                        .padding(.top, 28)
                }
                VStack(spacing: 4, content: footer).frame(maxWidth: 440).padding(.top, 16)
                Spacer(minLength: 32)
            }
            .padding(.horizontal, 20)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(p.bg)
    }
}

struct ErrorText: View {
    @Environment(\.palette) private var p
    let text: String?

    var body: some View {
        if let text, !text.isEmpty {
            Text(text)
                .font(.subheadline)
                .foregroundStyle(p.danger)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("auth-error")
        }
    }
}

/// Shown in the AutoFill extension before the app has a vault.
struct OpenAppFirst: View {
    @Environment(\.palette) private var p

    var body: some View {
        AuthShell(title: L("open_app_first_title"), subtitle: L("open_app_first_body"), showCard: false) {
            EmptyView()
        } footer: {
            EmptyView()
        }
    }
}

// MARK: - Setup

private enum SetupStep: Equatable {
    case choose
    case create
    case file(URL)
    case webdav
}

struct SetupView: View {
    @Environment(\.palette) private var p
    @EnvironmentObject private var store: VaultStore
    @EnvironmentObject private var entitlements: EntitlementStore
    @State private var step = SetupStep.choose
    @State private var picking = false
    @State private var error: String?

    var body: some View {
        switch step {
        case .choose:
            AuthShell(title: L("setup_title"), subtitle: L("setup_body")) {
                SourceChoice(icon: "plus.circle", title: L("setup_create"), detail: L("setup_create_body")) { step = .create }
                    .accessibilityIdentifier("setup-create")
                SourceChoice(icon: "icloud", title: L("setup_file"), detail: L("setup_file_body")) { picking = true }
                    .accessibilityIdentifier("setup-file")
                SourceChoice(
                    icon: "externaldrive.connected.to.line.below",
                    title: L("setup_webdav"),
                    detail: L("setup_webdav_body"),
                    badge: entitlements.isPro ? nil : L("pro_badge")
                ) {
                    if entitlements.isPro {
                        step = .webdav
                    } else {
                        entitlements.openPaywall(for: .webdav)
                    }
                }
                .accessibilityIdentifier("setup-webdav")
                ErrorText(text: error)
            } footer: {
                Text(L("setup_footer")).font(.caption).foregroundStyle(p.faint).multilineTextAlignment(.center)
            }
            .fileImporter(isPresented: $picking, allowedContentTypes: [.data]) { result in
                switch result {
                case let .success(url): step = .file(url)
                case let .failure(e): error = e.localizedDescription
                }
            }
        case .create:
            CreateVaultView { step = .choose }
        case let .file(url):
            FileSetupView(url: url) { step = .choose }
        case .webdav:
            WebDavSetupView { step = .choose }
        }
    }
}

private struct SourceChoice: View {
    @Environment(\.palette) private var p
    let icon: String
    let title: String
    let detail: String
    var badge: String? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Image(systemName: icon).font(.system(size: 22)).foregroundStyle(p.accent).frame(width: 36)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(title).font(.headline).foregroundStyle(p.text)
                        if badge != nil {
                            ProBadge()
                        }
                    }
                    Text(detail).font(.subheadline).foregroundStyle(p.muted).multilineTextAlignment(.leading)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(p.faint)
            }
            .padding(14)
            .background(p.surface2, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

struct FileSetupView: View {
    @Environment(\.palette) private var p
    @EnvironmentObject private var store: VaultStore
    let url: URL
    var dismissLabel: String = L("choose_another")
    let onBack: () -> Void
    var onSuccess: (() -> Void)? = nil
    @State private var master = ""
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        AuthShell(title: L("unlock_title"), subtitle: url.lastPathComponent) {
            FilledField(label: L("master_password"), text: $master, placeholder: L("placeholder_master_password"), secret: true, submitLabel: .go) { open() }
            ErrorText(text: error)
            PrimaryButton(title: L("open"), enabled: !master.isEmpty, busy: busy) { open() }
        } footer: {
            Button(dismissLabel) { onBack() }.font(.subheadline).foregroundStyle(p.muted).padding(8)
        }
    }

    private func open() {
        guard !busy, !master.isEmpty else { return }
        busy = true
        error = nil
        Task {
            do {
                try await store.setUpFile(url, masterPassword: master)
                onSuccess?()
            } catch {
                self.error = error.vaultMessage
            }
            busy = false
        }
    }
}

private struct CreateVaultView: View {
    @Environment(\.palette) private var p
    @EnvironmentObject private var store: VaultStore
    let onBack: () -> Void
    @State private var name = "Keepveil"
    @State private var master = ""
    @State private var confirm = ""
    @State private var busy = false
    @State private var error: String?

    private var ready: Bool { !master.isEmpty && !confirm.isEmpty }

    var body: some View {
        AuthShell(title: L("setup_create"), subtitle: L("setup_create_body")) {
            FilledField(label: L("vault_name"), text: $name, placeholder: "Keepveil", submitLabel: .next, identifier: "create-vault-name")
            FilledField(label: L("master_password"), text: $master, placeholder: L("placeholder_master_password"), secret: true, submitLabel: .next, identifier: "create-master-password")
            FilledField(label: L("confirm_password"), text: $confirm, placeholder: L("placeholder_confirm_password"), secret: true, submitLabel: .go, identifier: "create-confirm-password") { create() }
            ErrorText(text: error)
            PrimaryButton(title: L("create"), enabled: ready, busy: busy) { create() }
                .accessibilityIdentifier("create-submit")
        } footer: {
            Button(L("choose_another")) { onBack() }.font(.subheadline).foregroundStyle(p.muted).padding(8)
        }
    }

    private func create() {
        guard !busy, ready else { return }
        if master != confirm {
            error = L("err_password_mismatch")
            return
        }
        busy = true
        error = nil
        let vaultName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            do { try await store.createLocalVault(name: vaultName, masterPassword: master) } catch { self.error = error.vaultMessage }
            busy = false
        }
    }
}

struct WebDavSetupView: View {
    @Environment(\.palette) private var p
    @EnvironmentObject private var store: VaultStore
    let dismissLabel: String
    let onBack: () -> Void
    let onSuccess: (() -> Void)?
    private static let isChinese = Locale.preferredLanguages.first?.hasPrefix("zh") == true
    @State private var url: String
    @State private var user: String
    @State private var appPassword = ""
    @State private var path: String
    @State private var master = ""
    @State private var busy = false
    @State private var error: String?
    @State private var existingConflict: WebDavExistingVaultConflict?
    @State private var missingRemote: WebDavRemoteNotFoundConfirmation?

    init(
        initialURL: String? = nil,
        initialUser: String? = nil,
        initialPath: String? = nil,
        dismissLabel: String = L("choose_another"),
        onBack: @escaping () -> Void,
        onSuccess: (() -> Void)? = nil
    ) {
        self.dismissLabel = dismissLabel
        self.onBack = onBack
        self.onSuccess = onSuccess
        _url = State(initialValue: initialURL ?? (Self.isChinese ? "https://dav.jianguoyun.com/dav/" : ""))
        _user = State(initialValue: initialUser ?? "")
        _path = State(initialValue: initialPath ?? (Self.isChinese ? "/我的坚果云/Keepveil/Keepveil.kdbx" : "/Keepveil/Keepveil.kdbx"))
    }

    private var ready: Bool {
        !url.trimmingCharacters(in: .whitespaces).isEmpty
            && !user.trimmingCharacters(in: .whitespaces).isEmpty
            && !appPassword.isEmpty
            && !path.trimmingCharacters(in: .whitespaces).isEmpty
            && !master.isEmpty
    }

    var body: some View {
        AuthShell(title: L("setup_webdav"), subtitle: L("setup_webdav_hint")) {
            FilledField(label: L("setup_url"), text: $url, placeholder: "https://dav.example.com/dav/", keyboard: .URL, submitLabel: .next, identifier: "webdav-url")
            FilledField(label: L("setup_user"), text: $user, placeholder: L("placeholder_username"), keyboard: .emailAddress, submitLabel: .next)
            VStack(alignment: .leading, spacing: 6) {
                FilledField(label: L("setup_app_password"), text: $appPassword, placeholder: L("placeholder_app_password"), secret: true, submitLabel: .next)
                Text(L("setup_app_password_hint")).font(.caption).foregroundStyle(p.muted).padding(.leading, 4)
            }
            FilledField(label: L("setup_path"), text: $path, keyboard: .URL, submitLabel: .next, identifier: "webdav-path")
            FilledField(label: L("master_password"), text: $master, placeholder: L("placeholder_master_password"), secret: true, submitLabel: .go) { connect() }
            ErrorText(text: error)
            PrimaryButton(title: L("setup_connect"), enabled: ready, busy: busy) { connect() }
        } footer: {
            Button(dismissLabel) { onBack() }.font(.subheadline).foregroundStyle(p.muted).padding(8)
        }
        .confirmationDialog(
            L("webdav_existing_confirm"),
            isPresented: Binding(get: { existingConflict != nil }, set: { if !$0 { existingConflict = nil } }),
            titleVisibility: .visible
        ) {
            if let conflict = existingConflict, conflict.canMerge {
                Button(L("webdav_merge_both")) {
                    existingConflict = nil
                    connect(mode: .mergeWithCurrent)
                }
            }
            Button(L("webdav_use_remote"), role: .destructive) {
                existingConflict = nil
                connect(mode: .replaceCurrent)
            }
            Button(L("cancel"), role: .cancel) { existingConflict = nil }
        }
        .alert(
            L("webdav_create_remote_title"),
            isPresented: Binding(get: { missingRemote != nil }, set: { if !$0 { missingRemote = nil } })
        ) {
            Button(L("webdav_create_remote_confirm")) {
                missingRemote = nil
                connect(mode: .uploadCurrent)
            }
            Button(L("cancel"), role: .cancel) { missingRemote = nil }
        } message: {
            Text(L("webdav_create_remote_body", missingRemote?.remotePath ?? ""))
        }
    }

    private func connect(mode: WebDavConnectMode = .auto) {
        guard !busy, ready else { return }
        busy = true
        error = nil
        let config = WebDavConfig(url: url.trimmingCharacters(in: .whitespaces), username: user.trimmingCharacters(in: .whitespaces), password: appPassword, remotePath: path.trimmingCharacters(in: .whitespaces))
        Task {
            do {
                try await store.setUpWebDav(config, masterPassword: master, mode: mode)
                onSuccess?()
            } catch let conflict as WebDavExistingVaultConflict {
                existingConflict = conflict
            } catch let missing as WebDavRemoteNotFoundConfirmation {
                missingRemote = missing
            } catch {
                self.error = error.vaultMessage
            }
            busy = false
        }
    }
}

// MARK: - Unlock

struct UnlockView: View {
    @Environment(\.palette) private var p
    @Environment(\.scenePhase) private var scenePhase
    @EnvironmentObject private var store: VaultStore
    /// Called with the password after a successful typed unlock, to offer Face ID.
    let onOfferBiometric: (String) -> Void
    @State private var master = ""
    @State private var busy = false
    @State private var error: String?
    @State private var confirmSignOut = false
    @State private var triedBiometric = false

    private var biometricName: String? { Biometrics.name }
    private var hasBiometric: Bool { biometricName != nil && store.prefs.biometricEnabled }
    private var isForeground: Bool { !store.canSync || scenePhase == .active }

    var body: some View {
        AuthShell(title: L("unlock_title"), subtitle: store.prefs.source?.displayName) {
            FilledField(label: L("master_password"), text: $master, placeholder: L("placeholder_master_password"), secret: true, submitLabel: .go, identifier: "unlock-password") { unlock(master, offerBiometric: true) }
            ErrorText(text: error)
            PrimaryButton(title: L("unlock"), enabled: !master.isEmpty, busy: busy) { unlock(master, offerBiometric: true) }
                .accessibilityIdentifier("unlock-submit")
            if hasBiometric, let name = biometricName {
                TonalButton(title: L("unlock_biometric", name), icon: name == "Touch ID" ? "touchid" : "faceid") { unlockWithBiometric() }
            }
        } footer: {
            Button(L("sign_out")) { confirmSignOut = true }.font(.subheadline).foregroundStyle(p.muted).padding(8)
        }
        .onAppear {
            if store.consumeSuppressAutoBiometric() {
                triedBiometric = true
                return
            }
            maybeAutoUnlock()
        }
        .onChange(of: scenePhase) { _, newPhase in
            if newPhase == .active {
                maybeAutoUnlock()
            }
        }
        .confirmationDialog(
            L(store.prefs.source?.isLocal == true ? "sign_out_confirm_local" : "sign_out_confirm"),
            isPresented: $confirmSignOut,
            titleVisibility: .visible
        ) {
            Button(L(store.prefs.source?.isLocal == true ? "sign_out_delete_local" : "sign_out"), role: .destructive) {
                store.signOut()
            }
            Button(L("cancel"), role: .cancel) {}
        }
    }

    private func maybeAutoUnlock() {
        guard hasBiometric, !triedBiometric, isForeground else { return }
        triedBiometric = true
        unlockWithBiometric()
    }

    private func unlock(_ password: String, offerBiometric: Bool) {
        guard !busy, !password.isEmpty else { return }
        busy = true
        error = nil
        Task {
            do {
                try await store.unlock(masterPassword: password)
                if offerBiometric, biometricName != nil, !store.prefs.biometricEnabled { onOfferBiometric(password) }
            } catch {
                self.error = error.vaultMessage
            }
            busy = false
        }
    }

    private func unlockWithBiometric() {
        guard !busy else { return }
        busy = true
        error = nil
        let prompt = L("biometric_title")
        Task {
            do {
                let data = try await offMain { try Keychain.get(.masterPassword, prompt: prompt) }
                guard let password = String(data: data, encoding: .utf8) else { throw Keychain.Failure.notFound }
                try await store.unlock(masterPassword: password)
            } catch let failure as Keychain.Failure {
                switch failure {
                case .cancelled:
                    break
                case .notFound:
                    // Biometrics changed on this device: the stored password is gone for good.
                    store.disableBiometric()
                    error = L("biometric_invalidated")
                case .authFailed:
                    error = L("biometric_failed")
                case .status:
                    error = failure.vaultMessage
                }
            } catch {
                self.error = error.vaultMessage
            }
            busy = false
        }
    }
}
