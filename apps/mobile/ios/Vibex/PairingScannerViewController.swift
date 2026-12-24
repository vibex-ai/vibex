//
//  PairingScannerViewController.swift
//  Vibex
//
//  The pairing scanner: a full-screen camera with a viewfinder guide, close,
//  zoom toggle, tap-to-focus, pinch-to-zoom, a hint and a photo-library
//  fallback for when the code is already a screenshot.
//
//  It matches the Android shell's `ScannerActivity` — same layout, same copy,
//  same rule that only a `vibex://` pairing entry is accepted, and the same
//  "keep the scanner open" behavior when the person picked the wrong image.
//  iOS decodes the picked image with Vision, so no other framework is needed.
//

import AVFoundation
import PhotosUI
import UIKit
import Vision

@MainActor
final class PairingScannerViewController: UIViewController {
    /// The pairing entry the camera or the picked image held. Called once.
    var onCode: ((String) -> Void)?
    /// The scanner went away without a code (a cancel, a swipe down).
    var onClose: (() -> Void)?

    private let session = AVCaptureSession()
    private let previewLayer = AVCaptureVideoPreviewLayer()
    private let overlay = ViewfinderOverlay()
    private var videoDevice: AVCaptureDevice?
    private var rotationCoordinator: AVCaptureDevice.RotationCoordinator?
    private var rotationObservation: NSKeyValueObservation?
    private var zoomButton: UIButton?
    private var baseZoomFactor: CGFloat = 1.0
    private var pinchStartZoomFactor: CGFloat = 1.0
    private var maxZoomFactor: CGFloat = 1.0
    private var handled = false
    private var previewConfigured = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        configureControls()
        installGestures()
        requestCamera()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer.frame = view.bounds
        overlay.frame = view.bounds
        overlay.setNeedsDisplay()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        rotationObservation?.invalidate()
        rotationObservation = nil
        stopSession()
        if !handled {
            onClose?()
        }
    }

    // MARK: - Controls

    private func configureControls() {
        previewLayer.videoGravity = .resizeAspectFill
        view.layer.insertSublayer(previewLayer, at: 0)
        view.addSubview(overlay)

        let close = UIButton(type: .close)
        close.translatesAutoresizingMaskIntoConstraints = false
        close.tintColor = .white
        close.accessibilityLabel = Copy.text("Close scanner", "关闭扫码", "關閉掃描")
        close.addTarget(self, action: #selector(closeTapped), for: .touchUpInside)
        view.addSubview(close)

        let zoom = makePillButton(title: "1×")
        zoom.isHidden = true
        zoom.addTarget(self, action: #selector(zoomToggleTapped), for: .touchUpInside)
        view.addSubview(zoom)
        zoomButton = zoom

        let hint = UILabel()
        hint.translatesAutoresizingMaskIntoConstraints = false
        hint.text = Copy.text(
            "Scan the pairing QR code shown by Vibex, or pick a screenshot",
            "扫描 Vibex 显示的配对二维码，或选择一张截图",
            "掃描 Vibex 顯示的配對 QR Code，或選擇一張截圖"
        )
        hint.textColor = UIColor.white.withAlphaComponent(0.92)
        hint.font = .systemFont(ofSize: 15)
        hint.textAlignment = .center
        hint.numberOfLines = 2
        view.addSubview(hint)

        let pick = makePillButton(
            title: Copy.text("Choose from photos", "从相册选择", "從相簿選擇")
        )
        pick.addTarget(self, action: #selector(pickImageTapped), for: .touchUpInside)
        view.addSubview(pick)

        NSLayoutConstraint.activate([
            close.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            close.trailingAnchor.constraint(
                equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -12
            ),
            close.widthAnchor.constraint(equalToConstant: 44),
            close.heightAnchor.constraint(equalToConstant: 44),
            pick.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            pick.bottomAnchor.constraint(
                equalTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -28
            ),
            hint.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            hint.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),
            hint.bottomAnchor.constraint(equalTo: pick.topAnchor, constant: -16),
            zoom.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            zoom.bottomAnchor.constraint(equalTo: hint.topAnchor, constant: -14),
        ])
    }

    private func makePillButton(title: String) -> UIButton {
        var configuration = UIButton.Configuration.plain()
        configuration.title = title
        configuration.baseForegroundColor = .white
        configuration.contentInsets = NSDirectionalEdgeInsets(
            top: 12, leading: 24, bottom: 12, trailing: 24
        )
        let button = UIButton(configuration: configuration)
        button.translatesAutoresizingMaskIntoConstraints = false
        button.backgroundColor = UIColor.white.withAlphaComponent(0.2)
        button.layer.cornerRadius = 24
        button.layer.borderWidth = 1
        button.layer.borderColor = UIColor.white.withAlphaComponent(0.4).cgColor
        return button
    }

    private func installGestures() {
        let doubleTap = UITapGestureRecognizer(target: self, action: #selector(handleDoubleTap))
        doubleTap.numberOfTapsRequired = 2
        overlay.addGestureRecognizer(doubleTap)

        let tap = UITapGestureRecognizer(target: self, action: #selector(handleTap(_:)))
        tap.require(toFail: doubleTap)
        overlay.addGestureRecognizer(tap)

        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(handlePinch(_:)))
        overlay.addGestureRecognizer(pinch)
    }

    // MARK: - Camera

    private func requestCamera() {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            startSession()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { [weak self] granted in
                Task { @MainActor in
                    guard let self else { return }
                    if granted {
                        self.startSession()
                    } else {
                        self.showCameraPermissionError()
                    }
                }
            }
        default:
            showCameraPermissionError()
        }
    }

    private static func preferredBackCamera() -> AVCaptureDevice? {
        // Multi-camera virtual devices automatically switch to the macro lens
        // on Pro iPhones when held close to a desktop screen.
        let discovery = AVCaptureDevice.DiscoverySession(
            deviceTypes: [
                .builtInTripleCamera,
                .builtInDualWideCamera,
                .builtInDualCamera,
                .builtInWideAngleCamera,
            ],
            mediaType: .video,
            position: .back
        )
        return discovery.devices.first ?? AVCaptureDevice.default(for: .video)
    }

    private func startSession() {
        guard !previewConfigured else {
            startRunning()
            return
        }
        guard let camera = Self.preferredBackCamera(),
              let input = try? AVCaptureDeviceInput(device: camera),
              session.canAddInput(input)
        else {
            showCameraPermissionError()
            return
        }
        let metadata = AVCaptureMetadataOutput()
        guard session.canAddOutput(metadata) else {
            showCameraPermissionError()
            return
        }
        session.beginConfiguration()
        if session.canSetSessionPreset(.hd1920x1080) {
            session.sessionPreset = .hd1920x1080
        }
        session.addInput(input)
        session.addOutput(metadata)
        metadata.setMetadataObjectsDelegate(self, queue: .main)
        metadata.metadataObjectTypes = [.qr]
        session.commitConfiguration()

        videoDevice = camera
        configureCameraFocusAndZoom(camera)

        previewConfigured = true
        previewLayer.session = session
        // Follow the interface rotation dynamically via iOS 17's
        // `RotationCoordinator`, so iPhone portrait and iPad landscape both
        // keep the live camera preview upright.
        let coordinator = AVCaptureDevice.RotationCoordinator(
            device: camera,
            previewLayer: previewLayer
        )
        rotationCoordinator = coordinator
        applyPreviewRotation(coordinator.videoRotationAngleForHorizonLevelPreview)
        rotationObservation = coordinator.observe(
            \.videoRotationAngleForHorizonLevelPreview,
            options: [.new]
        ) { [weak self] _, change in
            guard let angle = change.newValue else { return }
            Task { @MainActor in
                self?.applyPreviewRotation(angle)
            }
        }
        startRunning()
    }

    private func applyPreviewRotation(_ angle: CGFloat) {
        if let connection = previewLayer.connection,
           connection.isVideoRotationAngleSupported(angle)
        {
            connection.videoRotationAngle = angle
        }
    }

    private func configureCameraFocusAndZoom(_ camera: AVCaptureDevice) {
        // Multi-camera virtual devices that include an ultra-wide lens start at
        // 0.5x (`videoZoomFactor == 1.0`), with the natural 1x wide lens at the
        // first switch-over factor. Wide+telephoto dual cameras start at wide.
        let startsWithUltraWide =
            camera.constituentDevices.first?.deviceType == .builtInUltraWideCamera
        let naturalWide = startsWithUltraWide
            ? (camera.virtualDeviceSwitchOverVideoZoomFactors.first.map {
                CGFloat(truncating: $0)
            } ?? 1.0)
            : 1.0
        baseZoomFactor = max(camera.minAvailableVideoZoomFactor, naturalWide)
        maxZoomFactor = min(camera.maxAvailableVideoZoomFactor, baseZoomFactor * 4.0)

        do {
            try camera.lockForConfiguration()
            if camera.isFocusModeSupported(.continuousAutoFocus) {
                camera.focusMode = .continuousAutoFocus
            }
            if camera.isAutoFocusRangeRestrictionSupported {
                camera.autoFocusRangeRestriction = .near
            }
            if camera.isSmoothAutoFocusSupported {
                camera.isSmoothAutoFocusEnabled = true
            }
            if camera.isExposureModeSupported(.continuousAutoExposure) {
                camera.exposureMode = .continuousAutoExposure
            }
            if baseZoomFactor >= camera.minAvailableVideoZoomFactor
                && baseZoomFactor <= camera.maxAvailableVideoZoomFactor
            {
                camera.videoZoomFactor = baseZoomFactor
            }
            camera.unlockForConfiguration()
        } catch {
            // Fall back to the camera's default configuration when locking fails.
        }
        updateZoomLabel()
    }

    private func setRelativeZoom(_ relativeFactor: CGFloat) {
        guard let camera = videoDevice, maxZoomFactor > baseZoomFactor else { return }
        let target = max(baseZoomFactor, min(maxZoomFactor, baseZoomFactor * relativeFactor))
        do {
            try camera.lockForConfiguration()
            camera.videoZoomFactor = target
            camera.unlockForConfiguration()
        } catch {
            return
        }
        updateZoomLabel()
    }

    private func updateZoomLabel() {
        guard let camera = videoDevice, let button = zoomButton else { return }
        let canZoom = maxZoomFactor >= baseZoomFactor * 1.5
        button.isHidden = !canZoom
        guard canZoom else { return }
        let relative = max(1.0, camera.videoZoomFactor / max(1.0, baseZoomFactor))
        let rounded = relative.rounded()
        let label = abs(relative - rounded) < 0.08
            ? "\(Int(rounded))×"
            : String(format: "%.1f×", relative)
        var configuration = button.configuration ?? UIButton.Configuration.plain()
        configuration.title = label
        button.configuration = configuration
    }

    @objc private func zoomToggleTapped() {
        guard let camera = videoDevice, maxZoomFactor >= baseZoomFactor * 1.5 else { return }
        let relative = camera.videoZoomFactor / max(1.0, baseZoomFactor)
        setRelativeZoom(relative < 1.5 ? 2.0 : 1.0)
    }

    @objc private func handleDoubleTap() {
        zoomToggleTapped()
    }

    @objc private func handlePinch(_ gesture: UIPinchGestureRecognizer) {
        guard let camera = videoDevice, maxZoomFactor > baseZoomFactor else { return }
        switch gesture.state {
        case .began:
            pinchStartZoomFactor = camera.videoZoomFactor / max(1.0, baseZoomFactor)
        case .changed:
            setRelativeZoom(pinchStartZoomFactor * gesture.scale)
        default:
            break
        }
    }

    @objc private func handleTap(_ gesture: UITapGestureRecognizer) {
        guard let camera = videoDevice else { return }
        let viewPoint = gesture.location(in: overlay)
        overlay.showFocusIndicator(at: viewPoint)
        let devicePoint = previewLayer.captureDevicePointConverted(fromLayerPoint: viewPoint)
        do {
            try camera.lockForConfiguration()
            if camera.isFocusPointOfInterestSupported {
                camera.focusPointOfInterest = devicePoint
                if camera.isFocusModeSupported(.continuousAutoFocus) {
                    camera.focusMode = .continuousAutoFocus
                } else if camera.isFocusModeSupported(.autoFocus) {
                    camera.focusMode = .autoFocus
                }
            }
            if camera.isExposurePointOfInterestSupported {
                camera.exposurePointOfInterest = devicePoint
                if camera.isExposureModeSupported(.continuousAutoExposure) {
                    camera.exposureMode = .continuousAutoExposure
                }
            }
            camera.unlockForConfiguration()
        } catch {
            // Focus point adjustment is best-effort.
        }
    }

    private func startRunning() {
        // `startRunning` blocks until the device is configured; it belongs off
        // the main thread. `AVCaptureSession` is documented as safe to start
        // from another thread, hence the unchecked box.
        let box = SessionBox(session: session)
        DispatchQueue.global(qos: .userInitiated).async {
            if !box.session.isRunning {
                box.session.startRunning()
            }
        }
    }

    private func stopSession() {
        if session.isRunning {
            session.stopRunning()
        }
    }

    // MARK: - Completion

    private func finishScan(_ value: String) {
        guard !handled else { return }
        handled = true
        UINotificationFeedbackGenerator().notificationOccurred(.success)
        stopSession()
        onCode?(value)
        dismiss(animated: true)
    }

    private static func isPairingEntry(_ value: String) -> Bool {
        value.hasPrefix("vibex://open/")
            || value.hasPrefix("vibex://pair#")
            || (value.hasPrefix("vibex://") && value.contains("#/pair/"))
    }

    private func showCameraPermissionError() {
        let alert = UIAlertController(
            title: Copy.text("Camera access unavailable", "无法使用相机", "無法使用相機"),
            message: Copy.text(
                "Allow camera access to scan the pairing code, or pick a screenshot "
                    + "from your photos.",
                "请允许访问相机以扫描配对码，或从相册选择一张截图。",
                "請允許存取相機以掃描配對碼，或從相簿選擇一張截圖。"
            ),
            preferredStyle: .alert
        )
        alert.addAction(
            UIAlertAction(
                title: Copy.text("Choose from photos", "从相册选择", "從相簿選擇"),
                style: .default
            ) { [weak self] _ in
                self?.pickImageTapped()
            }
        )
        alert.addAction(
            UIAlertAction(title: Copy.text("Close", "关闭", "關閉"), style: .cancel) {
                [weak self] _ in
                self?.dismiss(animated: true)
            }
        )
        present(alert, animated: true)
    }

    @objc private func closeTapped() {
        dismiss(animated: true)
    }

    // MARK: - Photo library

    @objc private func pickImageTapped() {
        var configuration = PHPickerConfiguration()
        configuration.filter = .images
        configuration.selectionLimit = 1
        let picker = PHPickerViewController(configuration: configuration)
        picker.delegate = self
        present(picker, animated: true)
    }

    /// Decodes a pairing entry out of an image the person picked.
    ///
    /// Staying on the scanner when nothing matches is deliberate: the person
    /// almost always picked the wrong screenshot, and dismissing would make
    /// them reopen the scanner to try the right one.
    private func scan(image: UIImage) {
        guard let cgImage = image.cgImage else {
            showNoPairingCodeFound()
            return
        }
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr]
        let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
        do {
            try handler.perform([request])
        } catch {
            showNoPairingCodeFound()
            return
        }
        for observation in request.results ?? [] {
            guard let value = observation.payloadStringValue,
                  Self.isPairingEntry(value)
            else {
                continue
            }
            finishScan(value)
            return
        }
        showNoPairingCodeFound()
    }

    private func showNoPairingCodeFound() {
        let alert = UIAlertController(
            title: Copy.text("No pairing code found", "没有找到配对码", "沒有找到配對碼"),
            message: Copy.text(
                "That image does not contain a Vibex pairing QR code.",
                "这张图片里没有 Vibex 配对二维码。",
                "這張圖片裡沒有 Vibex 配對 QR Code。"
            ),
            preferredStyle: .alert
        )
        alert.addAction(
            UIAlertAction(title: Copy.text("Try again", "重试", "重試"), style: .default)
        )
        present(alert, animated: true)
    }
}

// MARK: - Camera frames

extension PairingScannerViewController: AVCaptureMetadataOutputObjectsDelegate {
    // The output's queue is the main one, but the protocol is not isolated:
    // assert the actor rather than hop, so a frame cannot be decoded after the
    // scanner went away.
    nonisolated func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        MainActor.assumeIsolated {
            guard !handled else { return }
            for object in metadataObjects {
                guard let code = object as? AVMetadataMachineReadableCodeObject,
                      let value = code.stringValue,
                      Self.isPairingEntry(value)
                else {
                    continue
                }
                finishScan(value)
                return
            }
        }
    }
}

// MARK: - Picked images

extension PairingScannerViewController: PHPickerViewControllerDelegate {
    nonisolated func picker(
        _ picker: PHPickerViewController,
        didFinishPicking results: [PHPickerResult]
    ) {
        // The picker dismisses and then the image loads off the main thread;
        // the decode goes back to the actor once it is there.
        MainActor.assumeIsolated {
            picker.dismiss(animated: true)
        }
        guard let provider = results.first?.itemProvider,
              provider.canLoadObject(ofClass: UIImage.self)
        else {
            return
        }
        provider.loadObject(ofClass: UIImage.self) { [weak self] object, _ in
            guard let image = object as? UIImage else { return }
            Task { @MainActor in
                self?.scan(image: image)
            }
        }
    }
}

/// `AVCaptureSession` handed to a background queue: it is thread-safe for
/// `startRunning`, but not `Sendable`.
private struct SessionBox: @unchecked Sendable {
    let session: AVCaptureSession
}

// MARK: - Viewfinder

/// The scrim, corner brackets, and tap-to-focus ring around the scan area, as
/// the Android scanner draws them.
private final class ViewfinderOverlay: UIView {
    private var focusPoint: CGPoint?
    private var clearFocusTask: Task<Void, Never>?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .clear
        isOpaque = false
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) is not supported")
    }

    func showFocusIndicator(at point: CGPoint) {
        clearFocusTask?.cancel()
        focusPoint = point
        setNeedsDisplay()
        clearFocusTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(650))
            guard !Task.isCancelled else { return }
            self?.focusPoint = nil
            self?.setNeedsDisplay()
        }
    }

    override func draw(_ rect: CGRect) {
        guard let context = UIGraphicsGetCurrentContext() else { return }
        let side = max(120, min(280, min(rect.width, rect.height) - 48))
        let left = (rect.width - side) / 2
        let top = (rect.height - side) * 0.42
        let frame = CGRect(x: left, y: top, width: side, height: side)

        context.setFillColor(UIColor.black.withAlphaComponent(0.4).cgColor)
        context.fill(CGRect(x: 0, y: 0, width: rect.width, height: frame.minY))
        context.fill(
            CGRect(x: 0, y: frame.maxY, width: rect.width, height: rect.height - frame.maxY)
        )
        context.fill(CGRect(x: 0, y: frame.minY, width: frame.minX, height: frame.height))
        context.fill(
            CGRect(
                x: frame.maxX, y: frame.minY, width: rect.width - frame.maxX, height: frame.height
            )
        )

        context.setStrokeColor(UIColor.white.cgColor)
        context.setLineWidth(4)
        let arm = min(28, side * 0.2)
        for (start, end) in [
            (CGPoint(x: frame.minX, y: frame.minY), CGPoint(x: frame.minX + arm, y: frame.minY)),
            (CGPoint(x: frame.minX, y: frame.minY), CGPoint(x: frame.minX, y: frame.minY + arm)),
            (CGPoint(x: frame.maxX, y: frame.minY), CGPoint(x: frame.maxX - arm, y: frame.minY)),
            (CGPoint(x: frame.maxX, y: frame.minY), CGPoint(x: frame.maxX, y: frame.minY + arm)),
            (CGPoint(x: frame.minX, y: frame.maxY), CGPoint(x: frame.minX + arm, y: frame.maxY)),
            (CGPoint(x: frame.minX, y: frame.maxY), CGPoint(x: frame.minX, y: frame.maxY - arm)),
            (CGPoint(x: frame.maxX, y: frame.maxY), CGPoint(x: frame.maxX - arm, y: frame.maxY)),
            (CGPoint(x: frame.maxX, y: frame.maxY), CGPoint(x: frame.maxX, y: frame.maxY - arm)),
        ] {
            context.move(to: start)
            context.addLine(to: end)
        }
        context.strokePath()

        if let point = focusPoint {
            context.setStrokeColor(UIColor.white.withAlphaComponent(0.8).cgColor)
            context.setLineWidth(2)
            let radius: CGFloat = 26
            context.strokeEllipse(
                in: CGRect(
                    x: point.x - radius,
                    y: point.y - radius,
                    width: radius * 2,
                    height: radius * 2
                )
            )
        }
    }
}
