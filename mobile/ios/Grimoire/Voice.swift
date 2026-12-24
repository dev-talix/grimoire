import AVFoundation

/// Reads text aloud with the system voice, on the device. speak() resolves when the speech ends
/// or is stopped.
@MainActor
final class Voice: NSObject, AVSpeechSynthesizerDelegate {
    private let synthesizer = AVSpeechSynthesizer()
    private var waiting: [ObjectIdentifier: (started: () -> Void, ended: CheckedContinuation<Void, Never>)] = [:]

    var isActive: Bool { !waiting.isEmpty }

    override init() {
        super.init()
        synthesizer.delegate = self
    }

    /// The installed voices for the phone's language, best first. The old robotic ones are left out.
    static func installed() -> [[String: String]] {
        let current = AVSpeechSynthesisVoice.currentLanguageCode()
        return AVSpeechSynthesisVoice.speechVoices()
            .filter { $0.language.prefix(2) == current.prefix(2) && !$0.identifier.contains("speech.synthesis") && !$0.identifier.contains("eloquence") }
            .sorted { ($1.quality.rawValue, $0.name) < ($0.quality.rawValue, $1.name) }
            .map { voice in
                let region = voice.language == current ? nil : Locale(identifier: voice.language).region.flatMap { Locale.current.localizedString(forRegionCode: $0.identifier) }
                return ["id": voice.identifier, "name": [voice.name, region].compactMap { $0 }.joined(separator: ", ")]
            }
    }

    func speak(_ text: String, voice: String?, mic: String?, started: @escaping () -> Void) async {
        stop()
        let utterance = AVSpeechUtterance(string: text)
        utterance.voice = voice.flatMap { AVSpeechSynthesisVoice(identifier: $0) } ?? AVSpeechSynthesisVoice(language: AVSpeechSynthesisVoice.currentLanguageCode())
        let audio = AVAudioSession.sharedInstance()
        if (try? Microphone.useHeadset(mic)) != true {
            try? audio.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers])
        }
        try? audio.setActive(true)
        await withCheckedContinuation { continuation in
            waiting[ObjectIdentifier(utterance)] = (started, continuation)
            synthesizer.speak(utterance)
        }
    }

    func stop() {
        let stopped = waiting.values
        waiting.removeAll()
        if synthesizer.isSpeaking { synthesizer.stopSpeaking(at: .immediate) }
        if !stopped.isEmpty { Microphone.release() }
        stopped.forEach { $0.ended.resume() }
    }

    private func ended(_ id: ObjectIdentifier) {
        guard let speech = waiting.removeValue(forKey: id) else { return }
        if waiting.isEmpty { Microphone.release() }
        speech.ended.resume()
    }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didStart utterance: AVSpeechUtterance) {
        let id = ObjectIdentifier(utterance)
        Task { @MainActor in self.waiting[id]?.started() }
    }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        let id = ObjectIdentifier(utterance)
        Task { @MainActor in self.ended(id) }
    }

    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        let id = ObjectIdentifier(utterance)
        Task { @MainActor in self.ended(id) }
    }
}
