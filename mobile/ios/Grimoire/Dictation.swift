import AVFoundation
import Speech

/// Dictation that stays on the device. listen() resolves once: with the final transcript after
/// finish(), or with an error after cancel(), a stop, or a failure.
@MainActor
final class Dictation {
    private enum State { case idle, starting, listening, finishing }

    private var state = State.idle
    private var session = 0
    private var engine: AVAudioEngine?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var continuation: CheckedContinuation<String, Error>?
    private var transcript = ""
    private var continuous = false
    private var mic: String?
    private var pause: Task<Void, Never>?
    private var cancelledWhileStarting: String?

    var isActive: Bool { state != .idle }

    init() {
        NotificationCenter.default.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
            let began = (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt) == AVAudioSession.InterruptionType.began.rawValue
            guard began else { return }
            MainActor.assumeIsolated { self?.stop(reason: "Dictation stopped because something else took the microphone.") }
        }
        // The engine stops itself when a headset connects or disconnects.
        NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.microphoneChanged() }
        }
    }

    func listen(continuous: Bool, mic: String? = nil) async throws -> String {
        guard state == .idle else { throw BridgeError("Dictation is already running.") }
        self.continuous = continuous
        self.mic = mic
        Microphone.onCall = continuous
        state = .starting
        cancelledWhileStarting = nil
        do {
            try await Self.authorize()
            if let reason = cancelledWhileStarting { throw BridgeError(reason) }
            try start()
        } catch {
            teardown()
            throw error
        }
        return try await withCheckedThrowingContinuation { continuation = $0 }
    }

    func finish() throws {
        guard state == .listening else { throw BridgeError("Dictation isn't running.") }
        pause?.cancel()
        state = .finishing
        stopAudio()
        request?.endAudio()
        let current = session
        // The recognizer normally finalizes at once. Don't hang if it never does.
        Task {
            try? await Task.sleep(for: .seconds(5))
            guard current == session, state == .finishing else { return }
            if continuous { complete(.failure(BridgeError("Dictation timed out. Nothing was sent."))) }
            else { complete(.success(transcript)) }
        }
    }

    func cancel() {
        stop(reason: "Dictation was cancelled.")
    }

    func stop(reason: String) {
        switch state {
        case .idle: return
        case .starting: cancelledWhileStarting = reason
        case .listening, .finishing: complete(.failure(BridgeError(reason)))
        }
    }

    private func start() throws {
        guard let recognizer = SFSpeechRecognizer(locale: Locale.current) ?? SFSpeechRecognizer() else {
            throw BridgeError("Speech recognition doesn't support this iPhone's language.")
        }
        let language = Locale.current.localizedString(forIdentifier: recognizer.locale.identifier) ?? recognizer.locale.identifier
        guard recognizer.supportsOnDeviceRecognition else {
            throw BridgeError("This iPhone can't transcribe \(language) on the device, and Grimoire won't send audio to a server. Turning on Dictation in Settings, then General, then Keyboard, may download the on-device model.")
        }
        guard recognizer.isAvailable else { throw BridgeError("Speech recognition isn't available right now. Try again in a moment.") }

        let audio = AVAudioSession.sharedInstance()
        do {
            try Microphone.prepare(mic)
            try audio.setActive(true, options: .notifyOthersOnDeactivation)
        } catch {
            throw BridgeError("The microphone isn't available: \(error.localizedDescription)")
        }

        let engine = AVAudioEngine()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { throw BridgeError("This device has no microphone input.") }

        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = true
        request.addsPunctuation = true

        session += 1
        transcript = ""
        self.engine = engine
        self.request = request
        input.installTap(onBus: 0, bufferSize: 1024, format: nil, block: Self.tap(request))
        engine.prepare()
        do {
            try engine.start()
        } catch {
            throw BridgeError("The microphone couldn't start: \(error.localizedDescription)")
        }
        task = recognizer.recognitionTask(with: request, resultHandler: Self.results(for: self, session: session))
        state = .listening
        if continuous {
            let current = session
            pause = Task { [weak self] in
                try? await Task.sleep(for: .seconds(12))
                guard !Task.isCancelled, let self, self.session == current, self.state == .listening, self.transcript.isEmpty else { return }
                self.complete(.success(""))
            }
        }
    }

    private func microphoneChanged() {
        guard state == .listening, let engine, !engine.isRunning else { return }
        // The new microphone may record in another format, which needs a new request.
        if !transcript.isEmpty { try? finish(); return }
        pause?.cancel()
        stopAudio()
        request?.endAudio()
        task?.cancel()
        do { try start() } catch { complete(.failure(error)) }
    }

    private func update(session: Int, text: String?, isFinal: Bool, error: Error?) {
        guard session == self.session, state == .listening || state == .finishing else { return }
        if let text, !text.isEmpty, text != transcript {
            transcript = text
            if continuous, state == .listening, !isFinal {
                pause?.cancel()
                pause = Task { [weak self] in
                    try? await Task.sleep(for: .seconds(1))
                    guard !Task.isCancelled, let self, self.session == session else { return }
                    try? self.finish()
                }
            }
        }
        if isFinal {
            complete(.success(transcript))
        } else if let error {
            // Often "no speech detected" after finish. Keep what was heard.
            if !continuous, state == .finishing, !transcript.isEmpty {
                complete(.success(transcript))
            } else if continuous, state == .finishing, transcript.isEmpty {
                complete(.success(""))
            } else if state == .finishing {
                complete(.failure(BridgeError("Grimoire didn't hear anything.")))
            } else {
                complete(.failure(BridgeError("Dictation stopped: \(error.localizedDescription)")))
            }
        }
    }

    private func complete(_ result: Result<String, Error>) {
        let continuation = self.continuation
        teardown()
        continuation?.resume(with: result)
    }

    private func teardown() {
        pause?.cancel()
        pause = nil
        session += 1
        stopAudio()
        request?.endAudio()
        task?.cancel()
        task = nil
        request = nil
        continuation = nil
        state = .idle
        Microphone.release()
    }

    private func stopAudio() {
        guard let engine else { return }
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        self.engine = nil
    }

    // The tap and the result handler run off the main thread, so they are built outside the main actor.
    private nonisolated static func tap(_ request: SFSpeechAudioBufferRecognitionRequest) -> AVAudioNodeTapBlock {
        { buffer, _ in request.append(buffer) }
    }

    private nonisolated static func results(for owner: Dictation, session: Int) -> (SFSpeechRecognitionResult?, Error?) -> Void {
        { [weak owner] result, error in
            let text = result?.bestTranscription.formattedString
            let isFinal = result?.isFinal ?? false
            Task { @MainActor in owner?.update(session: session, text: text, isFinal: isFinal, error: error) }
        }
    }

    private nonisolated static func authorize() async throws {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized: break
        case .notDetermined:
            let status = await withCheckedContinuation { continuation in
                SFSpeechRecognizer.requestAuthorization { continuation.resume(returning: $0) }
            }
            guard status == .authorized else { throw BridgeError("Grimoire needs speech recognition for dictation. Turn it on in Settings, then Grimoire.") }
        case .restricted: throw BridgeError("Speech recognition is restricted on this iPhone.")
        default: throw BridgeError("Speech recognition is off for Grimoire. Turn it on in Settings, then Grimoire.")
        }
        switch AVAudioApplication.shared.recordPermission {
        case .granted: break
        case .undetermined:
            guard await AVAudioApplication.requestRecordPermission() else {
                throw BridgeError("Grimoire needs the microphone for dictation. Turn it on in Settings, then Grimoire.")
            }
        default: throw BridgeError("Microphone access is off for Grimoire. Turn it on in Settings, then Grimoire.")
        }
    }
}
