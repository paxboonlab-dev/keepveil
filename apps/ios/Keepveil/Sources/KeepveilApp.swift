import StoreKit
import SwiftUI

@main
struct KeepveilApp: App {
    @StateObject private var store: VaultStore
    @StateObject private var entitlements: EntitlementStore
    @Environment(\.scenePhase) private var phase
    @State private var backgroundSince: Date?

    #if DEBUG
    private static let isHostedUnitTest = ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
    #endif

    init() {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        if args.contains("--appstore-demo") {
            let demoStore = VaultStore()
            demoStore.seedAppStoreDemo()
            demoStore.prefs.proUnlocked = true
            _store = StateObject(wrappedValue: demoStore)
            _entitlements = StateObject(wrappedValue: EntitlementStore(prefs: demoStore.prefs, listenToTransactions: false, debugForcePro: true))
            return
        }
        if args.contains("--paywall-screenshot") {
            let demoStore = VaultStore()
            demoStore.seedAppStoreDemo()
            demoStore.prefs.resetProForTesting()
            let demoEntitlements = EntitlementStore(
                prefs: demoStore.prefs,
                listenToTransactions: false,
                debugForcePro: false,
                debugDisplayPrice: "$9.99"
            )
            demoEntitlements.presentedFeature = .webdav
            _store = StateObject(wrappedValue: demoStore)
            _entitlements = StateObject(wrappedValue: demoEntitlements)
            return
        }
        if args.contains("--uitesting-reset") {
            let prefs = Prefs()
            prefs.clear()
            if args.contains("--uitesting-pro") {
                prefs.proUnlocked = true
            } else {
                prefs.resetProForTesting()
            }
            let cache = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
            try? FileManager.default.removeItem(at: cache)
            let testStore = VaultStore()
            _store = StateObject(wrappedValue: testStore)
            let forcePro = args.contains("--uitesting-pro")
            _entitlements = StateObject(wrappedValue: EntitlementStore(prefs: testStore.prefs, listenToTransactions: false, debugForcePro: forcePro))
            return
        }
        if Self.isHostedUnitTest {
            let hostStore = VaultStore(canSync: false, publishesIdentities: false)
            _store = StateObject(wrappedValue: hostStore)
            _entitlements = StateObject(wrappedValue: EntitlementStore(prefs: hostStore.prefs, listenToTransactions: false))
            return
        }
        #endif
        let vaultStore = VaultStore()
        _store = StateObject(wrappedValue: vaultStore)
        _entitlements = StateObject(wrappedValue: EntitlementStore(prefs: vaultStore.prefs, listenToTransactions: true))
    }

    var body: some Scene {
        WindowGroup {
            Themed {
                RootView()
            }
            .environmentObject(store)
            .environmentObject(entitlements)
            .onChange(of: phase) { _, newPhase in
                switch newPhase {
                case .background:
                    backgroundSince = Date()
                    if store.prefs.autoLockMinutes == 0 { store.lock() }
                case .active:
                    #if DEBUG
                    if !Self.isHostedUnitTest {
                        Task {
                            await entitlements.refreshEntitlements(
                                checkLegacyAppTransaction: entitlements.shouldCheckLegacyAppTransaction
                            )
                        }
                    }
                    #else
                    Task {
                        await entitlements.refreshEntitlements(
                            checkLegacyAppTransaction: entitlements.shouldCheckLegacyAppTransaction
                        )
                    }
                    #endif
                    if let since = backgroundSince {
                        backgroundSince = nil
                        let minutes = store.prefs.autoLockMinutes
                        if minutes > 0, Date().timeIntervalSince(since) >= Double(minutes) * 60 {
                            store.lock()
                        } else {
                            // Back from another app or the Files app: pick up outside changes.
                            store.syncInBackground()
                        }
                    }
                default:
                    break
                }
            }
        }
    }
}

struct RootView: View {
    @Environment(\.palette) private var p
    @Environment(\.scenePhase) private var phase
    @Environment(\.requestReview) private var requestReview
    @EnvironmentObject private var store: VaultStore
    @EnvironmentObject private var entitlements: EntitlementStore

    var body: some View {
        AuthFlow { vault in
            VaultView(vault: vault)
        }
        .overlay {
            // Keep secrets out of the app switcher snapshot.
            if phase != .active && store.isUnlocked {
                ZStack {
                    p.bg.ignoresSafeArea()
                    VaultLogo(size: 72)
                }
                .transition(.opacity)
            }
        }
        .animation(.easeOut(duration: 0.15), value: phase == .active)
        .onAppear {
            entitlements.onProStateChanged = { isPro in
                store.handleProStateChanged(isPro)
            }
        }
        .sheet(item: $entitlements.presentedFeature) { feature in
            Themed {
                ProPaywallView(highlighted: feature)
            }
            .environmentObject(entitlements)
        }
        .task(id: store.reviewPromptNonce) {
            guard store.reviewPromptNonce > 0 else { return }
            #if DEBUG
            let args = ProcessInfo.processInfo.arguments
            guard !args.contains("--appstore-demo") && !args.contains("--uitesting-reset") else { return }
            #endif
            try? await Task.sleep(for: .seconds(1))
            guard !Task.isCancelled && phase == .active && store.isUnlocked else { return }
            requestReview()
        }
    }
}
