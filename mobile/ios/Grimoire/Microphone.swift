import AVFoundation

/// The microphones this iPhone can use: its own, and any headset or USB one that's connected.
@MainActor
enum Microphone {
    private(set) static var inputs: [AVAudioSessionPortDescription] = []
    /// During a call the session stays active between turns. Letting it go drops a headset's
    /// connection, which takes seconds to come back.
    static var onCall = false

    /// Call this while nothing plays or records. Bluetooth microphones only show once the category allows them.
    static func refresh() {
        let session = AVAudioSession.sharedInstance()
        try? allowHeadset(session)
        inputs = session.availableInputs ?? []
    }

    /// Sets the session up for the microphone the person picked. Without one, or once it's disconnected,
    /// iOS picks: a wired headset, or the iPhone's own.
    static func prepare(_ id: String?) throws {
        if try useHeadset(id) { return }
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .measurement, options: [.duckOthers])
        try session.setPreferredInput(session.availableInputs?.first { $0.uid == id })
    }

    /// Uses the picked microphone's headset for both listening and speech, if it is a Bluetooth one and
    /// connected. Switching between its call and music connections for every reply takes seconds.
    static func useHeadset(_ id: String?) throws -> Bool {
        guard let id else { return false }
        if !inputs.contains(where: { $0.uid == id }) { refresh() }
        guard inputs.contains(where: { $0.uid == id && $0.portType == .bluetoothHFP }) else { return false }
        let session = AVAudioSession.sharedInstance()
        try allowHeadset(session)
        guard let input = session.availableInputs?.first(where: { $0.uid == id }) else { return false }
        try session.setPreferredInput(input)
        return true
    }

    /// Lets other apps' audio back in, unless a call goes on.
    static func release() {
        guard !onCall else { return }
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private static func allowHeadset(_ session: AVAudioSession) throws {
        try session.setCategory(.playAndRecord, mode: .default, options: [.duckOthers, .allowBluetoothHFP])
    }
}
