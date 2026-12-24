//
//  AppDelegate.swift
//  Vibex
//
//  The shell's UIApplicationDelegate and UIWindowSceneDelegate.
//
//  `AppDelegate` installs notifications, registers Home Screen quick actions,
//  and hands scene lifecycle to `SceneDelegate`. `SceneDelegate` creates a
//  window bound to its `UIWindowScene` (required so iPadOS Split View and
//  Stage Manager report the actual scene bounds rather than `UIScreen.main`),
//  mounts the Rust app once, and forwards URLs (`vibex://`), quick actions,
//  and foreground/background transitions.
//
//  The app inside is one root for the whole process: the pairing page and the
//  session shell swap in place, so nothing here re-creates it on a
//  backgrounding, resize, or rotation.
//

import UIKit

@main
@MainActor
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [
            UIApplication.LaunchOptionsKey: Any
        ]?
    ) -> Bool {
        // Before the app runs, so a notification press that started the
        // process waits for it instead of being dropped.
        vibex_mobile_install_notifications()

        // Registered here rather than in `Info.plist`, so the action and its
        // handler's type cannot drift apart. The system keeps them across
        // launches; setting them again each launch is how a changed title or
        // icon reaches an installed app.
        application.shortcutItems = [
            UIApplicationShortcutItem(
                type: Shortcut.newSession,
                localizedTitle: Copy.text("New session", "新建会话", "新增工作階段"),
                localizedSubtitle: nil,
                icon: UIApplicationShortcutIcon(systemImageName: "square.and.pencil"),
                userInfo: nil
            )
        ]
        return true
    }

    func application(
        _ application: UIApplication,
        configurationForConnecting connectingSceneSession: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(
            name: "Default Configuration",
            sessionRole: connectingSceneSession.role
        )
        configuration.delegateClass = SceneDelegate.self
        return configuration
    }

    // MARK: - Shared routing

    /// Routes a `vibex://` link through the same channel a scanned code uses.
    ///
    /// The pairing page claims whatever entry it is given, so a link the
    /// system opened and a QR the camera read take one path: a pairing entry
    /// is a pairing entry. A link of another scheme is ignored rather than
    /// fed to the claimer.
    static func open(_ url: URL) {
        guard url.scheme == "vibex" else { return }
        if url.host == "share" {
            // The share extension's handoff: the text rides in this URL (or,
            // when it was too long, on the pasteboard it names).
            ShareIntake.take(from: url)
            return
        }
        url.absoluteString.withCString { vibex_mobile_scan_result($0) }
    }

    @discardableResult
    static func applyShortcut(_ item: UIApplicationShortcutItem?) -> Bool {
        guard let item, item.type == Shortcut.newSession else { return false }
        vibex_mobile_new_session()
        return true
    }
}

@MainActor
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private var app: UnsafeMutableRawPointer?
    private var bridge: HostBridge?

    func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }

        // The container the app mounts into: a plain, full-bleed view. The app
        // draws its own safe areas and status bar, so this controller adds
        // nothing on top of it. Binding the window to `windowScene` keeps
        // bounds accurate in iPadOS Split View, Slide Over, and Stage Manager.
        let root = UIViewController()
        root.view.backgroundColor = .systemBackground
        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = root
        window.makeKeyAndVisible()
        self.window = window

        let bridge = HostBridge(presenter: root)
        bridge.start()
        self.bridge = bridge
        app = vibex_mobile_attach(
            Unmanaged.passUnretained(root.view).toOpaque()
        )

        for context in connectionOptions.urlContexts {
            AppDelegate.open(context.url)
        }
        AppDelegate.applyShortcut(connectionOptions.shortcutItem)
    }

    func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) {
        for context in URLContexts {
            AppDelegate.open(context.url)
        }
    }

    func windowScene(
        _ windowScene: UIWindowScene,
        performActionFor shortcutItem: UIApplicationShortcutItem,
        completionHandler: @escaping (Bool) -> Void
    ) {
        completionHandler(AppDelegate.applyShortcut(shortcutItem))
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        bridge?.didEnterBackground()
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        bridge?.willEnterForeground()
    }

    func sceneDidDisconnect(_ scene: UIScene) {
        bridge?.stop()
        bridge = nil
        vibex_mobile_detach(app)
        app = nil
    }
}

/// The quick action types the app registers, and answers.
enum Shortcut {
    /// "New session": open the new-session composer.
    static let newSession = "ai.vibex.mobile.new-session"
}
