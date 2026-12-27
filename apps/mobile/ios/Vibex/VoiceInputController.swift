//
//  VoiceInputController.swift
//  Vibex
//
//  Owns iOS hold-to-talk voice input on the main actor.
//
//  Mirrors the Android `VoiceInputController` strategy:
//  - Uses Apple's system `SFSpeechRecognizer` first when speech recognition is
//    available and authorized, streaming interim transcripts and live metering;
//  - When system speech recognition is unavailable, denied, or fails before
//    capturing any speech — and desktop STT fallback is enabled
//    (`allowAudioFallback == true`) — falls back to recording a 16 kHz mono
//    PCM16 `.wav` clip via `AVAudioRecorder`, delivered to Rust for desktop
//    speech-to-text transcription.
//

import AVFoundation
import Foundation
import Speech
import os

@MainActor
final class VoiceInputController {
    var onCapabilitiesChanged: ((Bool, Bool) -> Void)?
    var onPartial: ((String) -> Void)?
    var onFinal: ((String) -> Void)?
    var onRecording: ((UInt64, UInt8) -> Void)?
    var onFallbackRecording: (() -> Void)?
    var onAudioClip: ((String, String, String) -> Void)?
    var onError: ((String) -> Void)?
    var onEnded: (() -> Void)?

    private enum Mode {
        case none
        case speechRecognizer
        case wavRecorder
    }

    private static let stopWatchdogNanoseconds: UInt64 = 1_800_000_000
    private static let meterIntervalNanoseconds: UInt64 = 120_000_000
    private static let minAudioDurationMs: UInt64 = 320
    private static let maxAudioDurationSeconds: TimeInterval = 120.0
    private static let minWavFileBytes: UInt64 = 44 + 640
    private static let stagingDirName = "shared_intake"

    private var mode: Mode = .none
    private var allowAudioFallback = true
    private var sessionGeneration: UInt64 = 0
    private var listening = false
    private var stopping = false
    private var cancelled = false
    private var resultDelivered = false
    private var speechProducedText = false
    private var lastPartial = ""
    private var startedAt = ContinuousClock.now
    private var reportedSystemSpeechAvailable = false

    // Live audio level computed on the audio render thread during AVAudioEngine capture.
    private let engineLevelLock = OSAllocatedUnfairLock<UInt8>(initialState: 6)

    // System SFSpeechRecognizer state
    private var audioEngine: AVAudioEngine?
    private var speechRecognizer: SFSpeechRecognizer?
    private var recognitionRequest: SFSpeechAudioBufferRecognitionRequest?
    private var recognitionTask: SFSpeechRecognitionTask?

    // Local 16 kHz mono PCM16 WAV fallback state
    private var audioRecorder: AVAudioRecorder?
    private var recordingURL: URL?

    // Timers
    private var meterTask: Task<Void, Never>?
    private var stopWatchdogTask: Task<Void, Never>?

    func hasSystemSpeechRecognizer() -> Bool {
        let status = SFSpeechRecognizer.authorizationStatus()
        if status == .denied || status == .restricted {
            return false
        }
        guard let recognizer = makeRecognizer() else {
            return false
        }
        return recognizer.isAvailable
    }

    func hasMicrophone() -> Bool {
        AVAudioSession.sharedInstance().isInputAvailable
    }

    func syncCapabilities() {
        let sys = hasSystemSpeechRecognizer()
        let mic = hasMicrophone()
        reportedSystemSpeechAvailable = sys
        onCapabilitiesChanged?(sys, mic)
    }

    func start(allowAudioFallback: Bool) {
        self.allowAudioFallback = allowAudioFallback
        syncCapabilities()

        if !hasSystemSpeechRecognizer() && (!allowAudioFallback || !hasMicrophone()) {
            onError?(Copy.text(
                "Voice input is unavailable on this device.",
                "当前设备暂不支持语音输入。",
                "目前裝置暫不支援語音輸入。"
            ))
            return
        }

        // 1. Microphone permission first (required for both system STT and WAV fallback).
        switch AVAudioApplication.shared.recordPermission {
        case .granted:
            proceedAfterMicrophonePermission(allowAudioFallback: allowAudioFallback)
        case .undetermined:
            // Release active hold state while the system permission prompt is visible.
            onEnded?()
            AVAudioApplication.requestRecordPermission { [weak self] granted in
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    self.syncCapabilities()
                    if !granted {
                        self.onError?(Self.micPermissionDeniedCopy)
                    }
                }
            }
        case .denied:
            onError?(Self.micPermissionDeniedCopy)
        @unknown default:
            onError?(Self.micPermissionDeniedCopy)
        }
    }

    func stop() {
        guard listening else {
            onEnded?()
            return
        }
        stopping = true
        stopMeterTask()

        switch mode {
        case .wavRecorder:
            finishWavRecording(deliver: true)
        case .speechRecognizer:
            stopAudioEngine()
            recognitionRequest?.endAudio()
            let generation = sessionGeneration
            stopWatchdogTask?.cancel()
            stopWatchdogTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: Self.stopWatchdogNanoseconds)
                guard let self, !Task.isCancelled else { return }
                self.handleStopWatchdog(generation: generation)
            }
        case .none:
            listening = false
            onEnded?()
        }
    }

    func cancelIfActive() {
        guard listening || mode != .none else { return }
        cancel()
    }

    func cancel() {
        sessionGeneration &+= 1
        cancelled = true
        listening = false
        stopping = false
        resultDelivered = true
        lastPartial = ""
        stopMeterTask()
        stopWatchdogTask?.cancel()
        stopWatchdogTask = nil

        switch mode {
        case .wavRecorder:
            finishWavRecording(deliver: false)
        case .speechRecognizer:
            cleanupSpeechRecognizer()
            deactivateAudioSession()
            mode = .none
            onEnded?()
        case .none:
            onEnded?()
        }
    }

    // MARK: - Startup & Fallback Flow

    private func proceedAfterMicrophonePermission(allowAudioFallback: Bool) {
        let speechStatus = SFSpeechRecognizer.authorizationStatus()
        let recognizer = makeRecognizer()
        let recognizerAvailable = recognizer?.isAvailable == true

        switch speechStatus {
        case .authorized:
            if let recognizer, recognizerAvailable {
                beginSessionState()
                if startSpeechRecognizer(recognizer) {
                    return
                }
                if allowAudioFallback {
                    if !startWavRecorder(notifyFallback: true) {
                        failSession(Copy.text(
                            "Failed to start microphone recording.",
                            "无法启动麦克风录音。",
                            "無法啟動麥克風錄音。"
                        ))
                    }
                    return
                }
                failSession(Copy.text(
                    "Speech recognition failed to start.",
                    "无法启动系统语音识别。",
                    "無法啟動系統語音辨識。"
                ))
                return
            }
        case .notDetermined:
            if recognizerAvailable {
                // Ask once for system speech recognition while releasing the hold state.
                onEnded?()
                SFSpeechRecognizer.requestAuthorization { [weak self] _ in
                    Task { @MainActor [weak self] in
                        self?.syncCapabilities()
                    }
                }
                return
            }
        case .denied, .restricted:
            break
        @unknown default:
            break
        }

        // System speech recognizer unavailable or refused.
        guard allowAudioFallback else {
            onError?(speechStatus == .denied || speechStatus == .restricted
                ? Self.speechPermissionDeniedCopy
                : Copy.text(
                    "System speech recognition is unavailable on this device.",
                    "当前设备不支持系统语音识别。",
                    "目前裝置不支援系統語音辨識。"
                ))
            return
        }

        beginSessionState()
        let notifyFallback = reportedSystemSpeechAvailable
        if !startWavRecorder(notifyFallback: notifyFallback) {
            failSession(Copy.text(
                "Failed to start microphone recording.",
                "无法启动麦克风录音。",
                "無法啟動麥克風錄音。"
            ))
        }
    }

    private func beginSessionState() {
        stopMeterTask()
        stopWatchdogTask?.cancel()
        stopWatchdogTask = nil
        cleanupSpeechRecognizer()
        cleanupWavRecorder(deleteFile: true)

        sessionGeneration &+= 1
        cancelled = false
        stopping = false
        resultDelivered = false
        speechProducedText = false
        lastPartial = ""
        startedAt = ContinuousClock.now
        listening = true
        engineLevelLock.withLock { $0 = 6 }
    }

    private func failSession(_ message: String) {
        stopMeterTask()
        stopWatchdogTask?.cancel()
        stopWatchdogTask = nil
        cleanupSpeechRecognizer()
        cleanupWavRecorder(deleteFile: true)
        deactivateAudioSession()
        listening = false
        stopping = false
        resultDelivered = true
        mode = .none
        onError?(message)
    }

    // MARK: - Apple SFSpeechRecognizer

    private func makeRecognizer() -> SFSpeechRecognizer? {
        SFSpeechRecognizer(locale: Locale.current) ?? SFSpeechRecognizer()
    }

    private func startSpeechRecognizer(_ recognizer: SFSpeechRecognizer) -> Bool {
        do {
            try activateRecordingAudioSession()
            let engine = AVAudioEngine()
            let inputNode = engine.inputNode
            let format = inputNode.outputFormat(forBus: 0)
            guard format.sampleRate > 0, format.channelCount > 0 else {
                return false
            }

            let request = SFSpeechAudioBufferRecognitionRequest()
            request.shouldReportPartialResults = true
            request.addsPunctuation = true

            let levelLock = engineLevelLock
            inputNode.removeTap(onBus: 0)
            inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
                request.append(buffer)
                let level = Self.computeBufferLevel(buffer)
                levelLock.withLock { $0 = level }
            }

            engine.prepare()
            try engine.start()

            let generation = sessionGeneration
            let task = recognizer.recognitionTask(with: request) { [weak self] result, error in
                let formatted = result?.bestTranscription.formattedString
                let isFinal = result?.isFinal ?? false
                let errorMessage = error?.localizedDescription
                let hasError = error != nil
                Task { @MainActor [weak self] in
                    self?.handleSpeechCallback(
                        generation: generation,
                        formattedText: formatted,
                        isFinal: isFinal,
                        hasError: hasError,
                        errorMessage: errorMessage
                    )
                }
            }

            speechRecognizer = recognizer
            audioEngine = engine
            recognitionRequest = request
            recognitionTask = task
            mode = .speechRecognizer
            startedAt = ContinuousClock.now
            onRecording?(0, 10)
            startMeterTask()
            return true
        } catch {
            cleanupSpeechRecognizer()
            deactivateAudioSession()
            mode = .none
            return false
        }
    }

    private func handleSpeechCallback(
        generation: UInt64,
        formattedText: String?,
        isFinal: Bool,
        hasError: Bool,
        errorMessage: String?
    ) {
        guard sessionGeneration == generation, !cancelled, !resultDelivered else {
            return
        }

        if let raw = formattedText {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                speechProducedText = true
                lastPartial = trimmed
                onPartial?(trimmed)
            }
        }

        if isFinal {
            finishSpeechRecognition(deliverFallbackPartial: true, errorMessage: nil)
            return
        }

        if hasError {
            // If SFSpeechRecognizer failed before recognizing any speech and
            // desktop STT fallback is enabled, switch smoothly to WAV capture.
            if !speechProducedText && lastPartial.isEmpty && listening && !stopping && allowAudioFallback {
                switchToWavRecorderFallback()
                return
            }
            if !lastPartial.isEmpty || stopping {
                finishSpeechRecognition(deliverFallbackPartial: true, errorMessage: nil)
            } else {
                finishSpeechRecognition(
                    deliverFallbackPartial: false,
                    errorMessage: errorMessage ?? Copy.text(
                        "Speech recognition failed.",
                        "语音识别失败。",
                        "語音辨識失敗。"
                    )
                )
            }
        }
    }

    private func handleStopWatchdog(generation: UInt64) {
        guard sessionGeneration == generation, !resultDelivered, mode == .speechRecognizer else {
            return
        }
        finishSpeechRecognition(deliverFallbackPartial: true, errorMessage: nil)
    }

    private func finishSpeechRecognition(deliverFallbackPartial: Bool, errorMessage: String?) {
        stopMeterTask()
        stopWatchdogTask?.cancel()
        stopWatchdogTask = nil
        cleanupSpeechRecognizer()
        deactivateAudioSession()

        listening = false
        stopping = false
        mode = .none
        resultDelivered = true

        let text = lastPartial.trimmingCharacters(in: .whitespacesAndNewlines)
        lastPartial = ""

        if cancelled {
            onEnded?()
        } else if deliverFallbackPartial && !text.isEmpty {
            onFinal?(text)
        } else if let errorMessage {
            onError?(errorMessage)
        } else {
            onEnded?()
        }
    }

    private func switchToWavRecorderFallback() {
        stopMeterTask()
        stopWatchdogTask?.cancel()
        stopWatchdogTask = nil
        cleanupSpeechRecognizer()
        mode = .none
        startedAt = ContinuousClock.now

        if !startWavRecorder(notifyFallback: true) {
            failSession(Copy.text(
                "Voice input failed to initialize.",
                "语音输入初始化失败。",
                "語音輸入初始化失敗。"
            ))
        }
    }

    private func stopAudioEngine() {
        if let engine = audioEngine {
            engine.inputNode.removeTap(onBus: 0)
            if engine.isRunning {
                engine.stop()
            }
        }
    }

    private func cleanupSpeechRecognizer() {
        stopAudioEngine()
        recognitionRequest?.endAudio()
        recognitionTask?.cancel()
        audioEngine = nil
        recognitionRequest = nil
        recognitionTask = nil
        speechRecognizer = nil
    }

    // MARK: - 16 kHz Mono PCM16 WAV Recorder (Desktop STT Fallback)

    private func startWavRecorder(notifyFallback: Bool) -> Bool {
        do {
            try activateRecordingAudioSession()
            let directory = FileManager.default.temporaryDirectory
                .appendingPathComponent(Self.stagingDirName, isDirectory: true)
            try FileManager.default.createDirectory(
                at: directory,
                withIntermediateDirectories: true
            )
            let stamp = Self.timestampString()
            let fileURL = directory.appendingPathComponent("voice-\(stamp).wav")

            let settings: [String: Any] = [
                AVFormatIDKey: Int(kAudioFormatLinearPCM),
                AVSampleRateKey: 16_000.0,
                AVNumberOfChannelsKey: 1,
                AVLinearPCMBitDepthKey: 16,
                AVLinearPCMIsBigEndianKey: false,
                AVLinearPCMIsFloatKey: false,
            ]

            let recorder = try AVAudioRecorder(url: fileURL, settings: settings)
            recorder.isMeteringEnabled = true
            guard recorder.prepareToRecord(),
                  recorder.record(forDuration: Self.maxAudioDurationSeconds)
            else {
                try? FileManager.default.removeItem(at: fileURL)
                deactivateAudioSession()
                return false
            }

            audioRecorder = recorder
            recordingURL = fileURL
            mode = .wavRecorder
            startedAt = ContinuousClock.now

            if notifyFallback {
                onFallbackRecording?()
            }
            onRecording?(0, 10)
            startMeterTask()
            return true
        } catch {
            cleanupWavRecorder(deleteFile: true)
            deactivateAudioSession()
            mode = .none
            return false
        }
    }

    private func finishWavRecording(deliver: Bool) {
        let elapsedMs = elapsedMilliseconds()
        let fileURL = recordingURL
        stopMeterTask()

        if let recorder = audioRecorder {
            if recorder.isRecording {
                recorder.stop()
            }
        }
        audioRecorder = nil
        recordingURL = nil
        deactivateAudioSession()

        listening = false
        stopping = false
        mode = .none
        resultDelivered = true

        guard deliver, !cancelled, elapsedMs >= Self.minAudioDurationMs, let fileURL else {
            if let fileURL {
                try? FileManager.default.removeItem(at: fileURL)
            }
            onEnded?()
            return
        }

        let attrs = try? FileManager.default.attributesOfItem(atPath: fileURL.path)
        let size = (attrs?[.size] as? NSNumber)?.uint64Value ?? 0
        guard size >= Self.minWavFileBytes else {
            try? FileManager.default.removeItem(at: fileURL)
            onEnded?()
            return
        }

        onAudioClip?(fileURL.path, fileURL.lastPathComponent, "audio/wav")
    }

    private func cleanupWavRecorder(deleteFile: Bool) {
        if let recorder = audioRecorder {
            if recorder.isRecording {
                recorder.stop()
            }
        }
        audioRecorder = nil
        if deleteFile, let url = recordingURL {
            try? FileManager.default.removeItem(at: url)
        }
        recordingURL = nil
    }

    // MARK: - Audio Session & Metering

    private func activateRecordingAudioSession() throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .measurement, options: [.duckOthers])
        try session.setActive(true, options: .notifyOthersOnDeactivation)
    }

    private func deactivateAudioSession() {
        try? AVAudioSession.sharedInstance().setActive(
            false,
            options: .notifyOthersOnDeactivation
        )
    }

    private func startMeterTask() {
        stopMeterTask()
        let generation = sessionGeneration
        meterTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: Self.meterIntervalNanoseconds)
                guard let self, !Task.isCancelled else { return }
                guard self.sessionGeneration == generation,
                      self.listening,
                      !self.cancelled,
                      !self.resultDelivered
                else { return }

                let elapsedMs = self.elapsedMilliseconds()
                switch self.mode {
                case .wavRecorder:
                    if let recorder = self.audioRecorder {
                        if !recorder.isRecording || elapsedMs >= UInt64(Self.maxAudioDurationSeconds * 1000) {
                            self.finishWavRecording(deliver: true)
                            return
                        }
                        recorder.updateMeters()
                        let power = recorder.averagePower(forChannel: 0)
                        self.onRecording?(elapsedMs, Self.normalizeDecibels(power))
                    }
                case .speechRecognizer:
                    let level = self.engineLevelLock.withLock { $0 }
                    self.onRecording?(elapsedMs, level)
                case .none:
                    return
                }
            }
        }
    }

    private func stopMeterTask() {
        meterTask?.cancel()
        meterTask = nil
    }

    private func elapsedMilliseconds() -> UInt64 {
        let duration = startedAt.duration(to: .now)
        let components = duration.components
        let secs = max(0, components.seconds)
        let msFromAtto = max(0, components.attoseconds / 1_000_000_000_000_000)
        return UInt64(secs) * 1000 + UInt64(msFromAtto)
    }

    private static func normalizeDecibels(_ dB: Float) -> UInt8 {
        if !dB.isFinite || dB <= -55 {
            return 6
        }
        let norm = min(max((dB + 55.0) / 55.0, 0.0), 1.0)
        return UInt8(min(max(Int(6.0 + norm * 94.0), 6), 100))
    }

    private nonisolated static func computeBufferLevel(_ buffer: AVAudioPCMBuffer) -> UInt8 {
        guard let channel = buffer.floatChannelData?[0] else {
            return 6
        }
        let frameCount = Int(buffer.frameLength)
        guard frameCount > 0 else {
            return 6
        }
        var sumSquares: Float = 0
        for i in 0..<frameCount {
            let sample = channel[i]
            sumSquares += sample * sample
        }
        let rms = sqrt(sumSquares / Float(frameCount))
        if rms <= 0.003 {
            return 6
        }
        let dB = 20.0 * log10(rms)
        let norm = min(max((dB + 55.0) / 55.0, 0.0), 1.0)
        return UInt8(min(max(Int(6.0 + norm * 94.0), 6), 100))
    }

    private static func timestampString() -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "MMdd-HHmmss-SSS"
        return formatter.string(from: Date())
    }

    private static var micPermissionDeniedCopy: String {
        Copy.text(
            "Microphone permission was denied.",
            "没有麦克风权限。",
            "沒有麥克風權限。"
        )
    }

    private static var speechPermissionDeniedCopy: String {
        Copy.text(
            "Speech recognition permission was denied.",
            "没有语音识别权限。",
            "沒有語音辨識權限。"
        )
    }
}
