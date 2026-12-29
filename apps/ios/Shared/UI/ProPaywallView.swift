import StoreKit
import SwiftUI

struct ProBadge: View {
    @Environment(\.palette) private var p

    var body: some View {
        Text(L("pro_badge"))
            .font(.system(size: 10.5, weight: .semibold))
            .tracking(0.3)
            .foregroundStyle(p.accent)
            .padding(.horizontal, 7)
            .padding(.vertical, 2.5)
            .background(p.accentSoft, in: Capsule())
    }
}

struct ProPaywallView: View {
    @Environment(\.palette) private var p
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var entitlements: EntitlementStore

    let highlighted: ProFeature

    private var highlightText: String? {
        switch highlighted {
        case .autofill: return L("pro_feature_autofill")
        case .webdav: return L("pro_feature_webdav")
        case .totp: return L("pro_feature_totp")
        case .general: return nil
        }
    }

    private var purchaseButtonTitle: String {
        if let price = entitlements.product?.displayPrice {
            return L("pro_unlock_price", price)
        }
        #if DEBUG
        if let debugPrice = entitlements.debugDisplayPrice {
            return L("pro_unlock_price", debugPrice)
        }
        #endif
        return L("pro_unlock")
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 14) {
                    VStack(spacing: 8) {
                        VaultLogo(size: 44)
                        if let highlightText {
                            Text(highlightText)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(p.accent)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 4)
                                .background(p.accentSoft, in: Capsule())
                        }
                        Text(L("pro_title"))
                            .font(.title2.weight(.semibold))
                            .foregroundStyle(p.text)
                            .accessibilityIdentifier("pro-paywall")
                        Text(L("pro_subtitle"))
                            .font(.callout)
                            .foregroundStyle(p.muted)
                            .multilineTextAlignment(.center)
                    }
                    .padding(.top, 4)

                    VStack(spacing: 10) {
                        ProFeatureRow(
                            icon: "key.fill",
                            title: L("pro_feature_autofill"),
                            detail: L("pro_feature_autofill_body"),
                            isHighlighted: highlighted == .autofill
                        )
                        Divider().overlay(p.hairline)
                        ProFeatureRow(
                            icon: "externaldrive.connected.to.line.below",
                            title: L("pro_feature_webdav"),
                            detail: L("pro_feature_webdav_body"),
                            isHighlighted: highlighted == .webdav
                        )
                        Divider().overlay(p.hairline)
                        ProFeatureRow(
                            icon: "clock.badge.checkmark",
                            title: L("pro_feature_totp"),
                            detail: L("pro_feature_totp_body"),
                            isHighlighted: highlighted == .totp
                        )
                    }
                    .padding(14)
                    .background(p.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(p.hairline, lineWidth: 1)
                    )

                    Text(L("pro_free_forever_note"))
                        .font(.footnote)
                        .foregroundStyle(p.muted)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 8)
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 12)
                .frame(maxWidth: 460)
                .frame(maxWidth: .infinity)
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                VStack(spacing: 10) {
                    if entitlements.isPro {
                        HStack(spacing: 8) {
                            Image(systemName: "checkmark.seal.fill")
                                .foregroundStyle(p.success)
                            Text(entitlements.isLegacyBuyer ? L("pro_legacy_badge") : L("pro_active"))
                                .font(.callout.weight(.semibold))
                                .foregroundStyle(p.text)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 14)
                        .background(p.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    } else {
                        ErrorText(text: entitlements.errorMessage)
                        if let status = entitlements.statusMessage, !status.isEmpty {
                            Text(status)
                                .font(.footnote)
                                .foregroundStyle(p.muted)
                                .multilineTextAlignment(.center)
                        }
                        PrimaryButton(
                            title: purchaseButtonTitle,
                            enabled: !entitlements.purchasing && !entitlements.restoring && !entitlements.loadingProduct,
                            busy: entitlements.purchasing || (entitlements.loadingProduct && entitlements.product == nil)
                        ) {
                            Task { await entitlements.purchase() }
                        }
                        .accessibilityIdentifier("pro-purchase-button")
                    }

                    Button {
                        Task { await entitlements.restore() }
                    } label: {
                        HStack(spacing: 6) {
                            if entitlements.restoring {
                                ProgressView().controlSize(.small)
                            }
                            Text(L("pro_restore"))
                        }
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(p.accent)
                    }
                    .disabled(entitlements.purchasing || entitlements.restoring)
                    .accessibilityIdentifier("pro-restore-button")

                    HStack(spacing: 14) {
                        Link(L("pro_privacy"), destination: ProProduct.privacyURL)
                        Text("·").foregroundStyle(p.faint)
                        Link(L("settings_support"), destination: ReviewPrompt.supportURL)
                    }
                    .font(.caption)
                    .foregroundStyle(p.muted)
                }
                .padding(.horizontal, 20)
                .padding(.top, 12)
                .padding(.bottom, 16)
                .frame(maxWidth: 460)
                .frame(maxWidth: .infinity)
                .background(p.bg)
                .overlay(alignment: .top) {
                    Rectangle().fill(p.hairline).frame(height: 0.5)
                }
            }
            .background(p.bg)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L("done")) { dismiss() }
                }
            }
        }
        .onChange(of: entitlements.isPro) { _, nowPro in
            if nowPro { dismiss() }
        }
        .task {
            if entitlements.product == nil {
                await entitlements.loadProduct()
            }
        }
    }
}

private struct ProFeatureRow: View {
    @Environment(\.palette) private var p
    let icon: String
    let title: String
    let detail: String
    let isHighlighted: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(isHighlighted ? p.accent : p.accentSoft)
                    .frame(width: 32, height: 32)
                Image(systemName: icon)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(isHighlighted ? Color.white : p.accent)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.headline)
                    .foregroundStyle(p.text)
                Text(detail)
                    .font(.subheadline)
                    .foregroundStyle(p.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
    }
}
