import XCTest

final class KeepveilUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    private func dismissSystemPasswordPromptIfNeeded(timeout: TimeInterval = 0.5) {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let notNow = springboard.buttons["Not Now"]
        if notNow.waitForExistence(timeout: timeout) {
            notNow.tap()
        }
    }

    private func saveScreenshot(_ name: String) {
        let shot = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: shot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func clearAndType(_ app: XCUIApplication, _ element: XCUIElement, _ text: String) {
        XCTAssertTrue(element.waitForExistence(timeout: 5), "Missing element: \(element)")
        element.tap()
        Thread.sleep(forTimeInterval: 0.4)
        element.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        Thread.sleep(forTimeInterval: 0.2)
        if let value = element.value as? String, !value.isEmpty {
            let deleteAll = String(repeating: XCUIKeyboardKey.delete.rawValue, count: max(value.count + 4, 20))
            element.typeText(deleteAll)
        }
        element.typeText(text)
    }

    private func typeInto(_ element: XCUIElement, _ text: String) {
        XCTAssertTrue(element.waitForExistence(timeout: 5), "Missing element: \(element)")
        element.tap()
        Thread.sleep(forTimeInterval: 0.5)
        element.typeText(text)
    }

    private func field(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        let tf = app.textFields[id]
        if tf.exists { return tf }
        let sf = app.secureTextFields[id]
        if sf.exists { return sf }
        return app.descendants(matching: .any)[id]
    }

    func testFullUserJourney() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--uitesting-reset", "--uitesting-pro", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()

        // 1. Setup screen: verify all 3 choices exist.
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons["setup-file"].exists)
        XCTAssertTrue(app.buttons["setup-webdav"].exists)
        saveScreenshot("01-setup")

        // 2. WebDAV defaults for English should NOT contain Chinese Jianguoyun URL/path.
        app.buttons["setup-webdav"].tap()
        let urlField = field(app, "webdav-url")
        XCTAssertTrue(urlField.waitForExistence(timeout: 5))
        let urlValue = (urlField.value as? String) ?? ""
        XCTAssertFalse(urlValue.contains("jianguoyun"), "EN locale should not prefill jianguoyun URL, got: \(urlValue)")
        let pathField = field(app, "webdav-path")
        let pathValue = (pathField.value as? String) ?? ""
        XCTAssertFalse(pathValue.contains("坚果云"), "EN locale should not prefill Chinese path, got: \(pathValue)")
        app.buttons["Choose another source"].tap()

        // 3. Create new local vault: verify mismatch validation, then create successfully.
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 5))
        app.buttons["setup-create"].tap()
        // Reveal both password fields during UI test to avoid iOS Simulator SecureTextField typing race
        // and verify the exact eye-toggle flow works.
        let eyeButtons = app.buttons.matching(identifier: "eye")
        XCTAssertTrue(eyeButtons.element(boundBy: 0).waitForExistence(timeout: 5))
        eyeButtons.element(boundBy: 0).tap()
        eyeButtons.element(boundBy: 0).tap()
        typeInto(field(app, "create-master-password"), "Master123!")
        typeInto(field(app, "create-confirm-password"), "Mismatch!")
        app.buttons["create-submit"].tap()
        XCTAssertTrue(app.staticTexts["auth-error"].waitForExistence(timeout: 5))

        clearAndType(app, field(app, "create-confirm-password"), "Master123!")
        XCTAssertEqual(field(app, "create-master-password").value as? String, "Master123!")
        XCTAssertEqual(field(app, "create-confirm-password").value as? String, "Master123!")
        if !app.buttons["create-submit"].isHittable { app.swipeUp() }
        app.buttons["create-submit"].tap()
        // Fallback: print error text if creation didn't advance.
        if !app.buttons["vault-new"].waitForExistence(timeout: 12) {
            let errText = app.staticTexts["auth-error"].exists ? app.staticTexts["auth-error"].label : "no auth-error"
            XCTFail("Expected vault-new after create-submit (auth-error: \(errText))")
        }

        // 4. Empty vault screen with local status.
        XCTAssertTrue(app.staticTexts["Saved on this device"].waitForExistence(timeout: 5))

        // 5. Create login with empty title validation first.
        app.buttons["vault-new"].tap()
        XCTAssertTrue(app.buttons["edit-save"].waitForExistence(timeout: 5))
        app.buttons["edit-save"].tap()
        XCTAssertTrue(app.staticTexts["edit-error"].waitForExistence(timeout: 5))

        // Fill GitHub login: generate password, favorite, TOTP, 3 URLs (delete middle & last -> regression test).
        typeInto(field(app, "edit-title"), "GitHub")
        typeInto(field(app, "edit-username"), "octocat")
        app.buttons["edit-generate"].tap()

        let favSwitch = app.switches["edit-favorite"]
        if app.keyboards.firstMatch.exists {
            if app.keyboards.buttons["next"].exists {
                // Keep simple: tap nav title or swipe down lightly on the list to dismiss keyboard.
            }
            app.navigationBars.firstMatch.tap()
            Thread.sleep(forTimeInterval: 0.4)
        }
        if favSwitch.waitForExistence(timeout: 3) {
            if !favSwitch.isHittable || favSwitch.frame.maxY > app.frame.height - 120 {
                app.swipeUp()
                Thread.sleep(forTimeInterval: 0.3)
            }
            favSwitch.tap()
        }

        let totp = field(app, "edit-totp")
        if !totp.isHittable { app.swipeUp() }
        typeInto(totp, "JBSWY3DPEHPK3PXP")

        let addUrl = app.buttons["edit-add-url"]
        if !addUrl.isHittable { app.swipeUp() }
        addUrl.tap()
        addUrl.tap()
        addUrl.tap()

        let urlFields = app.textFields.matching(identifier: "edit-url-field")
        XCTAssertEqual(urlFields.count, 3)
        urlFields.element(boundBy: 0).tap()
        urlFields.element(boundBy: 0).typeText("https://github.com")
        urlFields.element(boundBy: 1).tap()
        urlFields.element(boundBy: 1).typeText("https://gist.github.com")
        urlFields.element(boundBy: 2).tap()
        urlFields.element(boundBy: 2).typeText("example.org")

        let removeButtons = app.buttons.matching(identifier: "edit-remove-url")
        XCTAssertEqual(removeButtons.count, 3)
        removeButtons.element(boundBy: 1).tap() // remove middle
        XCTAssertEqual(app.textFields.matching(identifier: "edit-url-field").count, 2)
        app.buttons.matching(identifier: "edit-remove-url").element(boundBy: 1).tap() // remove last
        XCTAssertEqual(app.textFields.matching(identifier: "edit-url-field").count, 1)

        saveScreenshot("02-edit-form")
        app.buttons["edit-save"].tap()

        // 6. Detail view: reveal password, verify TOTP renders.
        XCTAssertTrue(app.buttons["detail-edit"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.staticTexts["octocat"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["detail-toggle-password"].waitForExistence(timeout: 5))
        app.buttons["detail-toggle-password"].tap()
        app.buttons["detail-copy-password"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["detail-totp"].waitForExistence(timeout: 5) || app.staticTexts["Verification code"].exists)
        saveScreenshot("03-item-detail")

        // Back to list on iPhone if NavigationStack pushed detail.
        if !app.buttons["vault-new"].exists && app.navigationBars.buttons.element(boundBy: 0).exists {
            app.navigationBars.buttons.element(boundBy: 0).tap()
        }

        // 7. Add second non-favorite item so Favorites and All items sections both render cleanly.
        XCTAssertTrue(app.buttons["vault-new"].waitForExistence(timeout: 5))
        app.buttons["vault-new"].tap()
        typeInto(field(app, "edit-title"), "Stripe")
        typeInto(field(app, "edit-username"), "billing@example.com")
        app.buttons["edit-generate"].tap()
        app.buttons["edit-save"].tap()

        XCTAssertTrue(app.buttons["detail-edit"].waitForExistence(timeout: 5))
        if !app.buttons["vault-new"].exists && app.navigationBars.buttons.element(boundBy: 0).exists {
            Thread.sleep(forTimeInterval: 0.5)
            app.navigationBars.buttons.element(boundBy: 0).tap()
            if !app.buttons["vault-new"].waitForExistence(timeout: 3), app.navigationBars.buttons.element(boundBy: 0).exists {
                app.navigationBars.buttons.element(boundBy: 0).tap()
            }
        }

        XCTAssertTrue(app.staticTexts["GitHub"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Stripe"].exists)
        saveScreenshot("04-vault-list")

        // 8. Search filtering.
        dismissSystemPasswordPromptIfNeeded()
        let searchField = app.searchFields.firstMatch
        XCTAssertTrue(searchField.waitForExistence(timeout: 5))
        searchField.tap()
        if !app.keyboards.firstMatch.waitForExistence(timeout: 3) {
            Thread.sleep(forTimeInterval: 0.3)
            searchField.tap()
            _ = app.keyboards.firstMatch.waitForExistence(timeout: 3)
        }
        if !app.keyboards.firstMatch.exists {
            app.swipeDown()
            Thread.sleep(forTimeInterval: 0.4)
            searchField.tap()
            _ = app.keyboards.firstMatch.waitForExistence(timeout: 4)
        }
        Thread.sleep(forTimeInterval: 0.3)
        let activeSearch = app.searchFields.firstMatch
        activeSearch.tap()
        activeSearch.typeText("Git")
        XCTAssertTrue(app.staticTexts["GitHub"].waitForExistence(timeout: 3))
        activeSearch.typeText("zzzzz")
        XCTAssertTrue(app.staticTexts["No matches"].waitForExistence(timeout: 3))
        if app.buttons["Cancel"].exists {
            app.buttons["Cancel"].tap()
        } else if app.buttons["Close"].exists {
            app.buttons["Close"].tap()
        } else if app.buttons["Clear text"].exists {
            app.buttons["Clear text"].tap()
        }
        Thread.sleep(forTimeInterval: 0.5)
        dismissSystemPasswordPromptIfNeeded()

        // 9. Open GitHub -> Edit -> Trash -> verify removed.
        let githubRow = app.buttons.matching(NSPredicate(format: "label CONTAINS 'GitHub'")).firstMatch
        if githubRow.waitForExistence(timeout: 5) {
            githubRow.tap()
        } else {
            let githubCell = app.staticTexts["GitHub"].firstMatch
            XCTAssertTrue(githubCell.waitForExistence(timeout: 5))
            githubCell.tap()
        }
        if !app.buttons["detail-edit"].waitForExistence(timeout: 5) {
            app.cells.containing(.staticText, identifier: "GitHub").firstMatch.tap()
        }
        XCTAssertTrue(app.buttons["detail-edit"].waitForExistence(timeout: 5))
        app.buttons["detail-edit"].tap()
        let trashBtn = app.buttons["edit-trash"]
        for _ in 0..<4 where !trashBtn.isHittable { app.swipeUp() }
        XCTAssertTrue(trashBtn.waitForExistence(timeout: 5))
        trashBtn.tap()
        let confirmSheetBtn = app.sheets.buttons["Move to trash"].firstMatch
        if confirmSheetBtn.waitForExistence(timeout: 3) {
            confirmSheetBtn.tap()
        } else {
            let matches = app.buttons.matching(identifier: "Move to trash")
            matches.element(boundBy: max(matches.count - 1, 0)).tap()
        }

        // 10. Lock -> wrong password error -> correct password unlock.
        XCTAssertTrue(app.buttons["vault-lock"].waitForExistence(timeout: 5))
        app.buttons["vault-lock"].tap()
        XCTAssertTrue(app.buttons["unlock-submit"].waitForExistence(timeout: 5))
        typeInto(field(app, "unlock-password"), "WrongPassword")
        app.buttons["unlock-submit"].tap()
        XCTAssertTrue(app.staticTexts["auth-error"].waitForExistence(timeout: 5))
        let unlockPw = field(app, "unlock-password")
        clearAndType(app, unlockPw, "Master123!")
        if !app.buttons["unlock-submit"].isHittable { app.swipeUp() }
        app.buttons["unlock-submit"].tap()
        XCTAssertTrue(app.buttons["vault-new"].waitForExistence(timeout: 12))

        // 11. More menu & Sign out confirmation dialog.
        app.buttons["vault-more"].tap()
        let signOutButton = app.buttons["Use another vault"]
        for _ in 0..<4 where !signOutButton.exists {
            app.swipeUp()
        }
        XCTAssertTrue(app.buttons["Auto-lock"].waitForExistence(timeout: 5) || signOutButton.waitForExistence(timeout: 5))
        if signOutButton.exists {
            signOutButton.tap()
            let confirmDialog = app.sheets.firstMatch
            XCTAssertTrue(confirmDialog.waitForExistence(timeout: 5))
            if app.buttons["Cancel"].exists {
                app.buttons["Cancel"].tap()
            } else if app.otherElements["PopoverDismissRegion"].exists {
                app.otherElements["PopoverDismissRegion"].tap()
            }
        }
    }

    func testChineseDarkModeSetupScreenshot() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--uitesting-reset", "--uitesting-pro", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launch()
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 8))
        saveScreenshot("05-setup-zh")
        app.buttons["setup-webdav"].tap()
        let urlField = field(app, "webdav-url")
        XCTAssertTrue(urlField.waitForExistence(timeout: 5))
        let urlValue = (urlField.value as? String) ?? ""
        XCTAssertTrue(urlValue.contains("jianguoyun"), "zh-Hans locale should prefill jianguoyun URL, got: \(urlValue)")
        saveScreenshot("06-webdav-zh")
    }

    func testCaptureAppStoreScreenshots() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--appstore-demo", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()

        // 1. Vault list with realistic demo logins.
        XCTAssertTrue(app.staticTexts["GitHub"].waitForExistence(timeout: 8))
        Thread.sleep(forTimeInterval: 0.4)
        saveScreenshot("01-vault-list")

        // 2. Item detail showing live TOTP countdown ring.
        app.staticTexts["GitHub"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["detail-totp"].waitForExistence(timeout: 5))
        Thread.sleep(forTimeInterval: 0.4)
        saveScreenshot("02-item-detail")

        // 3. New login sheet with generated password.
        if !app.buttons["vault-new"].isHittable {
            // iPhone NavigationStack: go back to the list first.
            let backButton = app.navigationBars.buttons.element(boundBy: 0)
            if backButton.exists { backButton.tap() }
        }
        XCTAssertTrue(app.buttons["vault-new"].waitForExistence(timeout: 5))
        app.buttons["vault-new"].tap()
        XCTAssertTrue(app.buttons["edit-generate"].waitForExistence(timeout: 5))
        app.buttons["edit-generate"].tap()
        Thread.sleep(forTimeInterval: 0.3)
        saveScreenshot("03-new-login")

        // 4. Clean setup screen highlighting KDBX 4 / iCloud / WebDAV choices.
        app.terminate()
        app.launchArguments = ["--uitesting-reset", "--uitesting-pro", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 8))
        Thread.sleep(forTimeInterval: 0.3)
        saveScreenshot("04-setup-sync")
    }

    func testSettingsSheetAndManualLock() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--appstore-demo", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()

        XCTAssertTrue(app.buttons["vault-more"].waitForExistence(timeout: 8))
        app.buttons["vault-more"].tap()

        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["settings-save-icloud"].waitForExistence(timeout: 5))
        let signOutButton = app.buttons["Use another vault"]
        for _ in 0..<4 where !signOutButton.exists {
            app.swipeUp()
        }
        XCTAssertTrue(signOutButton.waitForExistence(timeout: 5))

        signOutButton.tap()
        XCTAssertTrue(app.sheets.firstMatch.waitForExistence(timeout: 5) || app.buttons["Cancel"].waitForExistence(timeout: 5))
        if app.buttons["Cancel"].exists {
            app.buttons["Cancel"].tap()
        } else {
            let dismissRegions = app.otherElements.matching(identifier: "PopoverDismissRegion")
            if let topRegion = dismissRegions.allElementsBoundByIndex.last(where: { $0.isHittable }) {
                topRegion.tap()
            } else if dismissRegions.firstMatch.exists {
                dismissRegions.firstMatch.tap()
            }
        }

        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 5))
        app.buttons["Done"].tap()

        XCTAssertTrue(app.buttons["vault-lock"].waitForExistence(timeout: 5))
        app.buttons["vault-lock"].tap()
        XCTAssertTrue(app.buttons["unlock-submit"].waitForExistence(timeout: 5))
    }

    func testFreeTierPaywallGatesAndSettingsSheet() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--uitesting-reset", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()

        // 1. WebDAV setup is gated behind Pro paywall on the free tier.
        XCTAssertTrue(app.buttons["setup-webdav"].waitForExistence(timeout: 8))
        app.buttons["setup-webdav"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["pro-paywall"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["pro-purchase-button"].waitForExistence(timeout: 5))
        app.buttons["Done"].tap()

        // 2. Creating a local vault is free and password fields show localized placeholders.
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 5))
        app.buttons["setup-create"].tap()
        let masterField = field(app, "create-master-password")
        let confirmField = field(app, "create-confirm-password")
        XCTAssertTrue(masterField.waitForExistence(timeout: 5))
        XCTAssertTrue((masterField.placeholderValue ?? "").localizedCaseInsensitiveContains("password"))
        XCTAssertTrue((confirmField.placeholderValue ?? "").localizedCaseInsensitiveContains("password"))

        let eyeButtons = app.buttons.matching(identifier: "eye")
        XCTAssertTrue(eyeButtons.element(boundBy: 0).waitForExistence(timeout: 5))
        eyeButtons.element(boundBy: 0).tap()
        eyeButtons.element(boundBy: 0).tap()
        typeInto(field(app, "create-master-password"), "Master123!")
        typeInto(field(app, "create-confirm-password"), "Master123!")
        if !app.buttons["create-submit"].isHittable { app.swipeUp() }
        app.buttons["create-submit"].tap()
        XCTAssertTrue(app.buttons["vault-new"].waitForExistence(timeout: 12))

        // 3. TOTP entry can be saved for free, but live code is gated behind Pro.
        app.buttons["vault-new"].tap()
        typeInto(field(app, "edit-title"), "GitHub")
        typeInto(field(app, "edit-username"), "octocat")
        app.buttons["edit-generate"].tap()
        let totp = field(app, "edit-totp")
        if !totp.isHittable { app.swipeUp() }
        typeInto(totp, "JBSWY3DPEHPK3PXP")
        app.buttons["edit-save"].tap()

        XCTAssertTrue(app.buttons["detail-totp-locked"].waitForExistence(timeout: 8))
        XCTAssertFalse(app.descendants(matching: .any)["detail-totp"].exists)
        app.buttons["detail-totp-locked"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["pro-paywall"].waitForExistence(timeout: 5))
        saveScreenshot("paywall-totp")
        app.buttons["Done"].tap()

        // 4. Settings nested sheet opens Pro paywall cleanly and keeps iCloud export free.
        if !app.buttons["vault-more"].isHittable && app.navigationBars.buttons.element(boundBy: 0).exists {
            app.navigationBars.buttons.element(boundBy: 0).tap()
        }
        XCTAssertTrue(app.buttons["vault-more"].waitForExistence(timeout: 5))
        app.buttons["vault-more"].tap()
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["settings-save-icloud"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["settings-save-icloud"].isEnabled)
        XCTAssertTrue(app.buttons["settings-unlock-pro"].waitForExistence(timeout: 5))
        app.buttons["settings-unlock-pro"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["pro-paywall"].waitForExistence(timeout: 5))
        saveScreenshot("paywall-settings")
        let doneButtons = app.buttons.matching(identifier: "Done")
        let topDone = doneButtons.allElementsBoundByIndex.last(where: { $0.isHittable }) ?? doneButtons.element(boundBy: doneButtons.count - 1)
        topDone.tap()
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
    }

    private func dismissConfirmationDialog(_ app: XCUIApplication) {
        if app.buttons["Cancel"].exists && app.buttons["Cancel"].isHittable {
            app.buttons["Cancel"].tap()
            return
        }
        let dismissRegions = app.otherElements.matching(identifier: "PopoverDismissRegion")
        if let topRegion = dismissRegions.allElementsBoundByIndex.last(where: { $0.isHittable }) {
            topRegion.tap()
        } else if dismissRegions.firstMatch.exists {
            dismissRegions.firstMatch.tap()
        }
    }

    private func confirmMoveToTrash(_ app: XCUIApplication) {
        let confirmSheetBtn = app.sheets.buttons["Move to trash"].firstMatch
        if confirmSheetBtn.waitForExistence(timeout: 3) {
            confirmSheetBtn.tap()
        } else {
            let matches = app.buttons.matching(identifier: "Move to trash")
            matches.element(boundBy: max(matches.count - 1, 0)).tap()
        }
    }

    private func swipeTopListUp(_ app: XCUIApplication) {
        if let topList = app.collectionViews.allElementsBoundByIndex.last(where: { $0.isHittable }) {
            topList.swipeUp()
        } else {
            app.swipeUp()
        }
    }

    private func tapDetailEdit(_ app: XCUIApplication) {
        let editBtn = app.buttons["detail-edit"]
        XCTAssertTrue(editBtn.waitForExistence(timeout: 8))
        dismissSystemPasswordPromptIfNeeded(timeout: 2.5)
        // Tap by frame center to avoid iOS 27.3 XCUITest scrollToVisible {-1, -1} on NavigationBar buttons right after programmatic push.
        editBtn.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        if !app.buttons["edit-save"].waitForExistence(timeout: 2.5) {
            dismissSystemPasswordPromptIfNeeded(timeout: 1.0)
            editBtn.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        }
        XCTAssertTrue(app.buttons["edit-save"].waitForExistence(timeout: 5))
    }

    private func navigateBackFromTrash(_ app: XCUIApplication) {
        let trashBack = app.navigationBars["Trash"].buttons.firstMatch
        if trashBack.exists && trashBack.isHittable {
            trashBack.tap()
        } else if app.navigationBars.buttons["Settings"].exists {
            app.navigationBars.buttons["Settings"].tap()
        } else {
            app.navigationBars.buttons.element(boundBy: 0).tap()
        }
    }

    func testTrashLifecycleAndLocalSafetyDialogs() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--uitesting-reset", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launch()

        // 1. Create a local vault.
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 8))
        app.buttons["setup-create"].tap()
        let eyeButtons = app.buttons.matching(identifier: "eye")
        XCTAssertTrue(eyeButtons.element(boundBy: 0).waitForExistence(timeout: 5))
        eyeButtons.element(boundBy: 0).tap()
        eyeButtons.element(boundBy: 0).tap()
        typeInto(field(app, "create-master-password"), "Master123!")
        typeInto(field(app, "create-confirm-password"), "Master123!")
        if !app.buttons["create-submit"].isHittable { app.swipeUp() }
        app.buttons["create-submit"].tap()
        XCTAssertTrue(app.buttons["vault-new"].waitForExistence(timeout: 12))

        // 2. Create a login item.
        app.buttons["vault-new"].tap()
        typeInto(field(app, "edit-title"), "GitHub")
        typeInto(field(app, "edit-username"), "octocat")
        app.buttons["edit-generate"].tap()
        app.buttons["edit-save"].tap()

        // 3. Move to trash and verify updated Guideline 4.2 confirmation copy references Settings → Trash.
        tapDetailEdit(app)
        let trashBtn = app.buttons["edit-trash"]
        for _ in 0..<5 where !trashBtn.exists || !trashBtn.isHittable { swipeTopListUp(app) }
        XCTAssertTrue(trashBtn.waitForExistence(timeout: 5))
        trashBtn.tap()
        XCTAssertTrue(
            app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Settings'")).firstMatch.waitForExistence(timeout: 3),
            "Expected trash confirmation to reference Settings → Trash"
        )
        confirmMoveToTrash(app)

        // 4. Open Settings -> verify overwrite guard on "Open another iCloud / Files vault…".
        XCTAssertTrue(app.buttons["vault-more"].waitForExistence(timeout: 5))
        app.buttons["vault-more"].tap()
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
        let openIcloudBtn = app.buttons["settings-open-icloud"]
        for _ in 0..<3 where !openIcloudBtn.exists || !openIcloudBtn.isHittable { swipeTopListUp(app) }
        XCTAssertTrue(openIcloudBtn.waitForExistence(timeout: 5))
        openIcloudBtn.tap()
        XCTAssertTrue(app.buttons["Replace current vault"].waitForExistence(timeout: 5))
        dismissConfirmationDialog(app)

        // 5. Open Trash -> verify GitHub is listed -> Restore -> confirm empty.
        let trashNav = app.buttons["settings-trash"]
        for _ in 0..<3 where !trashNav.exists || !trashNav.isHittable { swipeTopListUp(app) }
        XCTAssertTrue(trashNav.waitForExistence(timeout: 5))
        trashNav.tap()
        XCTAssertTrue(app.staticTexts["GitHub"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["trash-restore"].waitForExistence(timeout: 5))
        app.buttons["trash-restore"].tap()
        XCTAssertTrue(app.staticTexts["trash-empty"].waitForExistence(timeout: 5))

        // Navigate back to Settings and dismiss back to vault list.
        navigateBackFromTrash(app)
        XCTAssertTrue(app.buttons["Done"].waitForExistence(timeout: 5))
        app.buttons["Done"].tap()
        XCTAssertTrue(app.staticTexts["GitHub"].waitForExistence(timeout: 5))

        // 6. Move GitHub to trash again -> open Trash -> permanently delete via single-layer alert.
        if !app.buttons["detail-edit"].isHittable {
            app.staticTexts["GitHub"].firstMatch.tap()
        }
        tapDetailEdit(app)
        let trashBtn2 = app.buttons["edit-trash"]
        for _ in 0..<5 where !trashBtn2.exists || !trashBtn2.isHittable { swipeTopListUp(app) }
        XCTAssertTrue(trashBtn2.waitForExistence(timeout: 5))
        trashBtn2.tap()
        confirmMoveToTrash(app)

        XCTAssertTrue(app.buttons["vault-more"].waitForExistence(timeout: 5))
        app.buttons["vault-more"].tap()
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 5))
        let trashNav2 = app.buttons["settings-trash"]
        for _ in 0..<3 where !trashNav2.exists || !trashNav2.isHittable { swipeTopListUp(app) }
        XCTAssertTrue(trashNav2.waitForExistence(timeout: 5))
        trashNav2.tap()
        XCTAssertTrue(app.buttons["trash-purge"].waitForExistence(timeout: 5))
        app.buttons["trash-purge"].tap()
        let purgeAlert = app.alerts.firstMatch
        XCTAssertTrue(purgeAlert.waitForExistence(timeout: 5))
        purgeAlert.buttons["Delete permanently"].tap()
        XCTAssertTrue(app.staticTexts["trash-empty"].waitForExistence(timeout: 5))

        // Navigate back to Settings and verify .local sign-out warning deletes vault cleanly.
        navigateBackFromTrash(app)
        let signOutBtn = app.buttons["settings-sign-out"]
        for _ in 0..<5 where !signOutBtn.exists || !signOutBtn.isHittable { swipeTopListUp(app) }
        XCTAssertTrue(signOutBtn.waitForExistence(timeout: 5))
        signOutBtn.tap()
        let deleteLocalBtn = app.buttons["Delete local vault"]
        XCTAssertTrue(deleteLocalBtn.waitForExistence(timeout: 5))
        deleteLocalBtn.tap()
        XCTAssertTrue(app.buttons["setup-create"].waitForExistence(timeout: 8))
    }
}
