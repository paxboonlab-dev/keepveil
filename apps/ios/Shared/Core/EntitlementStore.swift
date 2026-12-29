import Combine
import Foundation
import StoreKit

enum ProProduct {
    static let id = "com.paxboon.keepveil.pro"
    /// Builds 1 (1.0.0) and 2 (1.0.1) were paid upfront on the App Store and unlock Pro forever.
    static let legacyPaidMaxBuild = 2
    static let privacyURL = URL(string: "https://keepveil.paxboon.com/privacy")!

    /// On iOS, `AppTransaction.originalAppVersion` contains the original `CFBundleVersion` string.
    /// Non-integer strings (such as Simulator's `"1.0"`) intentionally return `false` so local
    /// StoreKit testing starts in the free tier.
    static func isLegacyPaidVersion(_ originalAppVersion: String?) -> Bool {
        guard let raw = originalAppVersion?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty,
              let build = Int(raw) else {
            return false
        }
        return build > 0 && build <= legacyPaidMaxBuild
    }
}

enum ProFeature: String, Identifiable {
    case autofill
    case webdav
    case totp
    case general

    var id: String { rawValue }
}

struct VerifiedAppTransactionInfo: Equatable, Sendable {
    let originalAppVersion: String
    let isProduction: Bool
}

@MainActor
final class EntitlementStore: ObservableObject {
    let prefs: Prefs
    private let debugForcePro: Bool?
    private let appTransactionProvider: @Sendable () async -> VerifiedAppTransactionInfo?
    private let currentEntitlementsProvider: @Sendable () async -> Bool
    private var updatesTask: Task<Void, Never>?
    private var inFlightAppTransactionTask: Task<VerifiedAppTransactionInfo?, Never>?
    private var entitlementMutationEpoch: UInt64 = 0

    @Published private(set) var isPro: Bool
    @Published private(set) var isLegacyBuyer: Bool
    @Published private(set) var product: Product?
    @Published private(set) var loadingProduct = false
    @Published private(set) var purchasing = false
    @Published private(set) var restoring = false
    @Published var statusMessage: String?
    @Published var errorMessage: String?
    @Published var presentedFeature: ProFeature?

    #if DEBUG
    @Published private(set) var debugSimulatingRevoked = false
    let debugDisplayPrice: String?
    #endif

    var onProStateChanged: ((Bool) -> Void)?

    private static var shouldAutoCheckAppTransaction: Bool {
        #if DEBUG
        return false
        #else
        return true
        #endif
    }

    var shouldCheckLegacyAppTransaction: Bool {
        !prefs.legacyAppTransactionChecked && Self.shouldAutoCheckAppTransaction
    }

    init(
        prefs: Prefs = Prefs(),
        listenToTransactions: Bool = true,
        debugForcePro: Bool? = nil,
        debugDisplayPrice: String? = nil,
        appTransactionProvider: (@Sendable () async -> VerifiedAppTransactionInfo?)? = nil,
        currentEntitlementsProvider: (@Sendable () async -> Bool)? = nil
    ) {
        self.prefs = prefs
        self.debugForcePro = debugForcePro
        self.appTransactionProvider = appTransactionProvider ?? {
            guard let appTxResult = try? await AppTransaction.shared,
                  case let .verified(appTx) = appTxResult else {
                return nil
            }
            return VerifiedAppTransactionInfo(
                originalAppVersion: appTx.originalAppVersion,
                isProduction: appTx.environment == .production
            )
        }
        self.currentEntitlementsProvider = currentEntitlementsProvider ?? {
            for await result in Transaction.currentEntitlements {
                guard case let .verified(transaction) = result else { continue }
                if transaction.productID == ProProduct.id && transaction.revocationDate == nil {
                    return true
                }
            }
            return false
        }
        #if DEBUG
        self.debugDisplayPrice = debugDisplayPrice
        #endif
        if let debugForcePro {
            isPro = debugForcePro
            isLegacyBuyer = false
        } else {
            #if DEBUG
            let simulatedRevoked = prefs.debugSimulatingRevoked
            debugSimulatingRevoked = simulatedRevoked
            if simulatedRevoked {
                isPro = false
                isLegacyBuyer = false
            } else {
                isPro = prefs.proUnlocked
                isLegacyBuyer = prefs.proSource == "legacy"
            }
            #else
            isPro = prefs.proUnlocked
            isLegacyBuyer = prefs.proSource == "legacy"
            #endif
        }

        if debugForcePro == nil && listenToTransactions {
            updatesTask = Task { [weak self] in
                for await result in Transaction.updates {
                    guard case let .verified(transaction) = result else { continue }
                    if transaction.productID == ProProduct.id {
                        await transaction.finish()
                        guard let self else { return }
                        await self.refreshEntitlements(
                            checkLegacyAppTransaction: self.shouldCheckLegacyAppTransaction
                        )
                    }
                }
            }
            Task { [weak self] in
                guard let self else { return }
                await self.loadProduct()
                await self.refreshEntitlements(
                    checkLegacyAppTransaction: self.shouldCheckLegacyAppTransaction
                )
            }
        }
    }

    deinit {
        updatesTask?.cancel()
    }

    func loadProduct() async {
        guard !loadingProduct else { return }
        loadingProduct = true
        defer { loadingProduct = false }
        do {
            let products = try await Product.products(for: [ProProduct.id])
            product = products.first(where: { $0.id == ProProduct.id })
        } catch {
            // Keep silent during background prefetch; purchase() surfaces errors explicitly.
        }
    }

    private func fetchAppTransactionCoalesced() async -> VerifiedAppTransactionInfo? {
        if let inFlight = inFlightAppTransactionTask {
            return await inFlight.value
        }
        let provider = appTransactionProvider
        let task = Task { await provider() }
        inFlightAppTransactionTask = task
        let result = await task.value
        inFlightAppTransactionTask = nil
        return result
    }

    func refreshEntitlements(checkLegacyAppTransaction: Bool = false) async {
        if debugForcePro != nil { return }
        #if DEBUG
        if debugSimulatingRevoked { return }
        #endif

        let startEpoch = entitlementMutationEpoch

        var hasLegacy = false
        var appTransactionVerified = false
        if checkLegacyAppTransaction,
           let appTx = await fetchAppTransactionCoalesced() {
            appTransactionVerified = true
            hasLegacy = ProProduct.isLegacyPaidVersion(appTx.originalAppVersion)
            if appTx.isProduction {
                prefs.legacyAppTransactionChecked = true
                prefs.legacyPaidBuyer = hasLegacy
            }
        }

        let hasIAP = await currentEntitlementsProvider()

        if debugForcePro != nil { return }
        #if DEBUG
        if debugSimulatingRevoked { return }
        #endif
        if entitlementMutationEpoch != startEpoch && !(hasIAP || hasLegacy || prefs.legacyPaidBuyer) {
            return
        }

        applyEntitlement(
            hasIAP: hasIAP,
            hasLegacy: hasLegacy,
            appTransactionVerified: appTransactionVerified
        )
    }

    func applyEntitlement(hasIAP: Bool, hasLegacy: Bool, appTransactionVerified: Bool) {
        let wasPro = isPro
        let effectiveLegacy = hasLegacy || prefs.legacyPaidBuyer
        if hasIAP || effectiveLegacy {
            let source = hasIAP ? "iap" : "legacy"
            prefs.proUnlocked = true
            prefs.proSource = source
            isPro = true
            isLegacyBuyer = !hasIAP && effectiveLegacy
        } else if prefs.proSource == "iap" || appTransactionVerified {
            prefs.proUnlocked = false
            prefs.proSource = nil
            isPro = false
            isLegacyBuyer = false
        }
        if isPro != wasPro {
            onProStateChanged?(isPro)
        }
    }

    func recordVerifiedPurchase() {
        entitlementMutationEpoch &+= 1
        applyEntitlement(hasIAP: true, hasLegacy: false, appTransactionVerified: true)
    }

    func preparePaywall() {
        statusMessage = nil
        errorMessage = nil
        if product == nil {
            Task { await loadProduct() }
        }
    }

    func openPaywall(for feature: ProFeature = .general) {
        preparePaywall()
        presentedFeature = feature
    }

    func purchase() async {
        guard !purchasing, !restoring else { return }
        statusMessage = nil
        errorMessage = nil
        purchasing = true
        defer { purchasing = false }

        if product == nil {
            await loadProduct()
        }
        guard let product else {
            errorMessage = L("pro_product_unavailable")
            return
        }

        do {
            let result = try await product.purchase()
            switch result {
            case let .success(verification):
                switch verification {
                case let .verified(transaction):
                    await transaction.finish()
                    #if DEBUG
                    debugSimulatingRevoked = false
                    prefs.debugSimulatingRevoked = false
                    #endif
                    recordVerifiedPurchase()
                    presentedFeature = nil
                case .unverified:
                    errorMessage = L("pro_purchase_unverified")
                }
            case .userCancelled:
                break
            case .pending:
                statusMessage = L("pro_pending")
            @unknown default:
                break
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func restore() async {
        guard !purchasing, !restoring else { return }
        #if DEBUG
        debugSimulatingRevoked = false
        prefs.debugSimulatingRevoked = false
        #endif
        statusMessage = nil
        errorMessage = nil
        restoring = true
        defer { restoring = false }

        do {
            try await AppStore.sync()
            await refreshEntitlements(checkLegacyAppTransaction: true)
            if isPro {
                statusMessage = L("pro_restored")
                presentedFeature = nil
            } else {
                statusMessage = L("pro_nothing_to_restore")
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    #if DEBUG
    func debugSimulateRevoked() {
        entitlementMutationEpoch &+= 1
        debugSimulatingRevoked = true
        prefs.debugSimulatingRevoked = true
        let wasPro = isPro
        prefs.proUnlocked = false
        prefs.proSource = nil
        isPro = false
        isLegacyBuyer = false
        statusMessage = nil
        errorMessage = nil
        if wasPro {
            onProStateChanged?(false)
        }
    }

    func debugForceUnlockPro() {
        debugSimulatingRevoked = false
        prefs.debugSimulatingRevoked = false
        recordVerifiedPurchase()
    }
    #endif
}
