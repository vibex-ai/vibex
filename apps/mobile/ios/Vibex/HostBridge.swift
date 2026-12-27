//
//  HostBridge.swift
//  Vibex
//
//  The shell's half of the Rust app's host seam.
//
//  The Rust app asks for the camera, Bonjour and the settings page by
//  queueing a request (`vibex_mobile_take_host_request`); this polls the
//  queue every 200 ms and opens the right surface. What those surfaces observe
//  comes back through the C functions in `VibexMobile.h`, which write into
//  the app's process-wide host channel — the same contract the Android host
//  implements in `HostBridge.java` and `MainActivity.java`.
//
//  One request is taken per poll: the queue is a button-press queue, not a
//  stream, and answering a scan or a camera asks the person for something
//  else before the next request makes sense.
//

import Network
import UIKit
import WebKit

/// The values `vibex_mobile_take_host_request` answers with.
enum HostRequest: Int32 {
    case none = 0
    case scan = 1
    case discoveryStart = 2
    case discoveryStop = 3
    case camera = 4
    case appSettings = 5
    case voiceStart = 6
    case voiceStop = 7
    case voiceCancel = 8
    case voiceStartSystemOnly = 9
}

@MainActor
final class HostBridge {
    /// The view controller the scanner and the camera are presented over.
    private weak var presenter: UIViewController?
    private let discovery = LanDiscovery()
    private let camera = CameraCapture()
    private let voice = VoiceInputController()

    /// Whether a scanner is already up: a second press of Scan while it is
    /// open must not stack a second full-screen camera.
    private var scanning = false
    private var takingPhoto = false
    private var pollTask: Task<Void, Never>?
    private weak var activeHtmlSheet: SandboxedHtmlSheetViewController?
    private var pathMonitor: NWPathMonitor?
    private let pathQueue = DispatchQueue(label: "ai.vibex.mobile.network")
    private var lastNetworkSignature: String?

    /// The background task that keeps the process runnable while the app is
    /// away, and whether the app asked for one.
    private var backgroundTask: UIBackgroundTaskIdentifier = .invalid
    private var wantsBackground = false

    init(presenter: UIViewController) {
        self.presenter = presenter
        discovery.onEvent = { json in
            json.withCString { vibex_mobile_discovery_event($0) }
        }
        camera.onPhoto = { path in
            path.withCString { vibex_mobile_camera_photo($0) }
        }
        camera.onFailure = { reason in
            reason.withCString { vibex_mobile_camera_failed($0) }
        }
        voice.onCapabilitiesChanged = { systemSpeech, microphone in
            vibex_mobile_set_voice_capabilities(systemSpeech ? 1 : 0, microphone ? 1 : 0)
        }
        voice.onPartial = { text in
            text.withCString { vibex_mobile_voice_partial($0) }
        }
        voice.onFinal = { text in
            text.withCString { vibex_mobile_voice_final($0) }
        }
        voice.onRecording = { elapsedMs, level in
            vibex_mobile_voice_recording(elapsedMs, level)
        }
        voice.onFallbackRecording = {
            vibex_mobile_voice_fallback_recording()
        }
        voice.onAudioClip = { path, label, mimeType in
            path.withCString { p in
                label.withCString { l in
                    mimeType.withCString { m in
                        vibex_mobile_voice_audio_clip(p, l, m)
                    }
                }
            }
        }
        voice.onError = { reason in
            reason.withCString { vibex_mobile_voice_error($0) }
        }
        voice.onEnded = {
            vibex_mobile_voice_ended()
        }
    }

    /// Tells the app what this shell can do, then starts answering it.
    ///
    /// Called before the app is mounted: `scanner_available` decides whether
    /// Scan opens this shell's camera or falls back to the photo picker, and
    /// `discovery_available` whether Find asks Bonjour or browses mDNS in
    /// Rust.
    func start() {
        vibex_mobile_set_scanner_available(1)
        vibex_mobile_set_camera_available(1)
        vibex_mobile_set_discovery_available(1)
        voice.syncCapabilities()
        if let name = UIDevice.current.name.nilIfEmpty {
            name.withCString { vibex_mobile_set_device_name($0) }
        }
        startNetworkMonitor()
        // One task, not one per poll: the queue is answered on the main actor
        // for as long as the shell runs.
        pollTask?.cancel()
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(40))
                guard let self, !Task.isCancelled else { return }
                self.poll()
            }
        }
    }

    func stop() {
        pollTask?.cancel()
        pollTask = nil
        voice.cancelIfActive()
        stopNetworkMonitor()
        discovery.stop()
        endBackgroundTask()
    }

    private func startNetworkMonitor() {
        stopNetworkMonitor()
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let satisfied = path.status == .satisfied
            let interfaces = path.availableInterfaces
                .filter { path.usesInterfaceType($0.type) }
                .map { "\($0.type):\($0.name)" }
                .sorted()
                .joined(separator: ",")
            let signature = "\(satisfied)|\(interfaces)"
            Task { @MainActor [weak self] in
                guard let self else { return }
                if let previous = self.lastNetworkSignature {
                    if previous != signature {
                        self.lastNetworkSignature = signature
                        vibex_mobile_network_changed()
                    }
                } else {
                    self.lastNetworkSignature = signature
                }
            }
        }
        pathMonitor = monitor
        monitor.start(queue: pathQueue)
    }

    private func stopNetworkMonitor() {
        pathMonitor?.cancel()
        pathMonitor = nil
        lastNetworkSignature = nil
    }

    /// Answers queued requests and applies pending state changes.
    private func poll() {
        // An unknown code is the app asking for something this shell does not
        // know; it is left alone rather than guessed at.
        while true {
            let code = vibex_mobile_take_host_request()
            guard code != 0 else { break }
            switch HostRequest(rawValue: code) ?? .none {
            case .scan:
                openScanner()
            case .discoveryStart:
                discovery.start()
            case .discoveryStop:
                discovery.stop()
            case .camera:
                openCamera()
            case .appSettings:
                openAppSettings()
            case .voiceStart:
                voice.start(allowAudioFallback: true)
            case .voiceStop:
                voice.stop()
            case .voiceCancel:
                voice.cancel()
            case .voiceStartSystemOnly:
                voice.start(allowAudioFallback: false)
            case .none:
                break
            }
        }

        if let rawPtr = vibex_mobile_take_html_sheet_json() {
            let json = String(cString: rawPtr)
            vibex_mobile_free_string(rawPtr)
            openHtmlSheet(json: json)
        }

        if let repliesPtr = vibex_mobile_take_html_sheet_bridge_replies_json() {
            let repliesJson = String(cString: repliesPtr)
            vibex_mobile_free_string(repliesPtr)
            deliverHtmlSheetBridgeReplies(json: repliesJson)
        }

        switch vibex_mobile_take_keep_screen_on() {
        case 1:
            UIApplication.shared.isIdleTimerDisabled = true
        case 0:
            UIApplication.shared.isIdleTimerDisabled = false
        default:
            break
        }

        switch vibex_mobile_take_connection_service() {
        case 1:
            wantsBackground = true
            beginBackgroundTaskIfNeeded()
        case 0:
            wantsBackground = false
            endBackgroundTask()
        default:
            break
        }
    }

    // MARK: - Sandboxed HTML Sheet

    private struct HtmlSheetPayload: Decodable {
        let surfaceId: String
        let revision: UInt32
        let title: String
        let originLabel: String?
        let html: String
    }

    private struct HtmlSheetBridgeReply: Decodable {
        let surfaceId: String
        let requestId: String
        let responseJson: String
        let openUrl: String?
    }

    private func openHtmlSheet(json: String) {
        guard let presenter,
              let data = json.data(using: .utf8),
              let payload = try? JSONDecoder().decode(HtmlSheetPayload.self, from: data)
        else { return }
        if presenter.presentedViewController != nil {
            return
        }
        let sheet = SandboxedHtmlSheetViewController(
            surfaceId: payload.surfaceId,
            revision: payload.revision,
            sheetTitle: payload.title,
            originLabel: payload.originLabel ?? "",
            html: payload.html
        )
        activeHtmlSheet = sheet
        let nav = UINavigationController(rootViewController: sheet)
        nav.modalPresentationStyle = .pageSheet
        nav.preferredContentSize = CGSize(width: 720, height: 820)
        presenter.present(nav, animated: true)
    }

    private func deliverHtmlSheetBridgeReplies(json: String) {
        guard let data = json.data(using: .utf8),
              let replies = try? JSONDecoder().decode([HtmlSheetBridgeReply].self, from: data)
        else { return }
        for reply in replies {
            activeHtmlSheet?.deliverBridgeReply(
                surfaceId: reply.surfaceId,
                requestId: reply.requestId,
                responseJson: reply.responseJson
            )
            if let rawUrl = reply.openUrl?.nilIfEmpty, let url = URL(string: rawUrl) {
                UIApplication.shared.open(url)
            }
        }
    }

    // MARK: - Scanning

    /// Opens the pairing scanner.
    ///
    /// The scanner has its own photo-library fallback, so a refused camera
    /// still leaves a way in instead of a dead button.
    private func openScanner() {
        guard !scanning, let presenter else { return }
        scanning = true
        let scanner = PairingScannerViewController()
        scanner.onCode = { [weak self] value in
            value.withCString { vibex_mobile_scan_result($0) }
            self?.scanning = false
        }
        scanner.onClose = { [weak self] in
            self?.scanning = false
        }
        scanner.modalPresentationStyle = .fullScreen
        if presenter.presentedViewController != nil {
            // Something the person opened is in front (an alert, a sheet): a
            // scanner behind it would never be seen. The app asks again.
            scanning = false
            return
        }
        presenter.present(scanner, animated: true)
    }

    // MARK: - Camera

    /// Opens the camera for a composer attachment.
    ///
    /// The photo is written as a JPEG under the app's caches and the app reads
    /// the bytes; a failure is reported with its reason because the camera UI
    /// is `UIImagePickerController`'s, which has nowhere to say it.
    private func openCamera() {
        guard !takingPhoto, let presenter else { return }
        if presenter.presentedViewController != nil {
            return
        }
        takingPhoto = true
        camera.present(from: presenter) { [weak self] in
            self?.takingPhoto = false
        }
    }

    // MARK: - Settings

    private func openAppSettings() {
        guard let url = URL(string: UIApplication.openSettingsURLString) else { return }
        UIApplication.shared.open(url)
    }

    // MARK: - Background

    /// Asks the system for time to finish what the app is doing, as iOS has no
    /// foreground service: the runtime's connection and an in-flight turn keep
    /// running until the system takes the time back (about 30 seconds).
    func beginBackgroundTaskIfNeeded() {
        guard wantsBackground, backgroundTask == .invalid else { return }
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "vibex.connection") {
            [weak self] in
            // Expired: nothing may run now. Drop the assertion; the next
            // backgrounding begins a new one.
            self?.endBackgroundTask()
        }
    }

    func endBackgroundTask() {
        guard backgroundTask != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }

    /// The app went to the background with a connection: hold the task now.
    func didEnterBackground() {
        voice.cancelIfActive()
        beginBackgroundTaskIfNeeded()
    }

    /// The app is back: a task begun while it was away ends when it becomes
    /// active, and the queue begins a new one on the next backgrounding while
    /// the runtime is still connected.
    func willEnterForeground() {
        endBackgroundTask()
        voice.syncCapabilities()
        vibex_mobile_connection_wake()
    }
}

private final class WeakScriptMessageHandler: NSObject, WKScriptMessageHandler {
    private weak var delegate: WKScriptMessageHandler?

    init(delegate: WKScriptMessageHandler) {
        self.delegate = delegate
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        delegate?.userContentController(userContentController, didReceive: message)
    }
}

@MainActor
private final class SandboxedHtmlSheetViewController: UIViewController, WKNavigationDelegate,
    WKUIDelegate, WKScriptMessageHandler
{
    private let surfaceId: String
    private let revision: UInt32
    private let html: String
    private var webView: WKWebView?

    init(
        surfaceId: String,
        revision: UInt32,
        sheetTitle: String,
        originLabel: String,
        html: String
    ) {
        self.surfaceId = surfaceId
        self.revision = revision
        self.html = html
        super.init(nibName: nil, bundle: nil)
        let trimmedTitle = sheetTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let baseTitle = trimmedTitle.isEmpty ? "Agent Canvas" : trimmedTitle
        let trimmedOrigin = originLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        self.title = trimmedOrigin.isEmpty ? baseTitle : "\(trimmedOrigin) · \(baseTitle)"
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            barButtonSystemItem: .close,
            target: self,
            action: #selector(closeSheet)
        )

        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = true
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.userContentController.add(
            WeakScriptMessageHandler(delegate: self),
            name: "vibexBridge"
        )

        let web = WKWebView(frame: .zero, configuration: config)
        web.translatesAutoresizingMaskIntoConstraints = false
        web.navigationDelegate = self
        web.uiDelegate = self
        web.isOpaque = false
        web.backgroundColor = .systemBackground
        view.addSubview(web)
        NSLayoutConstraint.activate([
            web.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            web.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            web.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            web.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        webView = web
        web.loadHTMLString(html, baseURL: nil)
    }

    deinit {
        webView?.configuration.userContentController.removeScriptMessageHandler(
            forName: "vibexBridge"
        )
    }

    @objc private func closeSheet() {
        dismiss(animated: true)
    }

    func deliverBridgeReply(surfaceId targetSurfaceId: String, requestId: String, responseJson: String) {
        guard let webView else { return }
        if !targetSurfaceId.isEmpty && targetSurfaceId != self.surfaceId {
            return
        }
        guard let reqData = try? JSONSerialization.data(withJSONObject: [requestId]),
              let reqArrayJson = String(data: reqData, encoding: .utf8)
        else { return }
        let js =
            "window.__vibexResolveBridge && window.__vibexResolveBridge((\(reqArrayJson))[0], \(responseJson));"
        webView.evaluateJavaScript(js, completionHandler: nil)
    }

    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
    ) {
        let urlString = navigationAction.request.url?.absoluteString
        let isInitialLoad =
            navigationAction.navigationType == .other
            && (urlString == nil || urlString == "about:blank")
        decisionHandler(isInitialLoad ? .allow : .cancel)
    }

    func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        return nil
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        let mode = traitCollection.userInterfaceStyle == .dark ? "dark" : "light"
        webView.evaluateJavaScript("window.vibex && window.vibex.setTheme('\(mode)');", completionHandler: nil)
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        guard message.name == "vibexBridge",
              let body = message.body as? [String: Any],
              let messageType = body["type"] as? String
        else { return }
        let targetSurface = (body["surfaceId"] as? String) ?? surfaceId
        let targetRevision = (body["revision"] as? NSNumber)?.uint32Value ?? revision

        if messageType == "vibex:action" {
            let actionId = (body["actionId"] as? String) ?? ""
            var valuesJson = "{}"
            if let payload = body["payload"],
               JSONSerialization.isValidJSONObject(payload),
               let data = try? JSONSerialization.data(withJSONObject: payload),
               let serialized = String(data: data, encoding: .utf8)
            {
                valuesJson = serialized
            }
            targetSurface.withCString { sid in
                actionId.withCString { aid in
                    valuesJson.withCString { vjson in
                        vibex_mobile_html_sheet_action(sid, targetRevision, aid, vjson)
                    }
                }
            }
        } else if messageType == "vibex:mcp_request" {
            guard JSONSerialization.isValidJSONObject(body),
                  let data = try? JSONSerialization.data(withJSONObject: body),
                  let bodyJson = String(data: data, encoding: .utf8)
            else { return }
            let sentinel = "__vibex_mcp_request__"
            targetSurface.withCString { sid in
                sentinel.withCString { aid in
                    bodyJson.withCString { vjson in
                        vibex_mobile_html_sheet_action(sid, targetRevision, aid, vjson)
                    }
                }
            }
        }
    }
}

extension String {
    /// This string, or `nil` when it is empty.
    var nilIfEmpty: String? {
        isEmpty ? nil : self
    }
}
