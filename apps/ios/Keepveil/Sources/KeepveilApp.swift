import StoreKit
import SwiftUI

@main
struct KeepveilApp: App {
    @StateObject private var store: VaultStore
    @Environment(\.scenePhase) private var phase
    @State private var backgroundSince: Date?

    init() {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        if args.contains("--appstore-demo") {
            let demoStore = VaultStore()
            demoStore.seedAppStoreDemo()
            _store = StateObject(wrappedValue: demoStore)
            return
        }
        if args.contains("--uitesting-reset") {
            Prefs().clear()
            let cache = Prefs.cacheDirectory.appendingPathComponent("vault.kdbx")
            try? FileManager.default.removeItem(at: cache)
        }
        #endif
        _store = StateObject(wrappedValue: VaultStore())
    }

    var body: some Scene {
        WindowGroup {
            Themed {
                RootView()
            }
            .environmentObject(store)
            .onChange(of: phase) { _, newPhase in
                switch newPhase {
                case .background:
                    backgroundSince = Date()
                    if store.prefs.autoLockMinutes == 0 { store.lock() }
                case .active:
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
        .task(id: store.reviewPromptNonce) {
            guard store.reviewPromptNonce > 0 else { return }
            let args = ProcessInfo.processInfo.arguments
            guard !args.contains("--appstore-demo") && !args.contains("--uitesting-reset") else { return }
            try? await Task.sleep(for: .seconds(1))
            guard !Task.isCancelled && phase == .active && store.isUnlocked else { return }
            requestReview()
        }
    }
}
