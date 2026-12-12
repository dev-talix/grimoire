import AVFoundation
import UIKit

/// A full-screen QR scanner. It reports the first code's raw text, or an error when cancelled.
final class ScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "dev.talix.grimoire.scanner")
    private let onFinish: (Result<String, Error>) -> Void
    private var finished = false
    private var setupError: String?

    init(onFinish: @escaping (Result<String, Error>) -> Void) {
        self.onFinish = onFinish
        super.init(nibName: nil, bundle: nil)
        modalPresentationStyle = .fullScreen
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    nonisolated static func authorize() async throws {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: break
        case .notDetermined:
            guard await AVCaptureDevice.requestAccess(for: .video) else {
                throw BridgeError("Grimoire needs the camera to scan the pairing code. Turn it on in Settings, then Grimoire.")
            }
        case .restricted: throw BridgeError("The camera is restricted on this iPhone.")
        default: throw BridgeError("Camera access is off for Grimoire. Turn it on in Settings, then Grimoire.")
        }
        guard AVCaptureDevice.default(for: .video) != nil else { throw BridgeError("This device has no camera.") }
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black

        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        view.layer.addSublayer(preview)

        let title = UILabel()
        title.text = "Scan the pairing code on your Mac"
        title.textColor = .white
        title.font = .preferredFont(forTextStyle: .headline)
        title.adjustsFontForContentSizeCategory = true
        title.textAlignment = .center
        title.numberOfLines = 0

        let cancel = UIButton(configuration: .filled(), primaryAction: UIAction(title: "Cancel") { [weak self] _ in
            self?.finish(.failure(BridgeError("Scanning was cancelled.")))
        })

        for subview in [title, cancel] as [UIView] {
            subview.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(subview)
        }
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            title.topAnchor.constraint(equalTo: guide.topAnchor, constant: 24),
            title.leadingAnchor.constraint(equalTo: guide.leadingAnchor, constant: 24),
            title.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -24),
            cancel.bottomAnchor.constraint(equalTo: guide.bottomAnchor, constant: -24),
            cancel.centerXAnchor.constraint(equalTo: guide.centerXAnchor),
        ])

        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device), session.canAddInput(input)
        else { return setupError = "The camera couldn't start." }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return setupError = "The camera couldn't start." }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        guard output.availableMetadataObjectTypes.contains(.qr) else { return setupError = "This camera can't read QR codes." }
        output.metadataObjectTypes = [.qr]
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        // Dismissing before the presentation finishes would be ignored, so setup errors wait until now.
        if let setupError { finish(.failure(BridgeError(setupError))) }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        view.layer.sublayers?.first { $0 is AVCaptureVideoPreviewLayer }?.frame = view.bounds
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        let session = session
        // startRunning blocks, so it stays off the main thread.
        queue.async { if !session.isRunning, !session.inputs.isEmpty { session.startRunning() } }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        let session = session
        queue.async { session.stopRunning() }
    }

    nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let value = objects.lazy.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }.first
        // The delegate queue is main.
        MainActor.assumeIsolated {
            guard let value else { return }
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            finish(.success(value))
        }
    }

    private func finish(_ result: Result<String, Error>) {
        guard !finished else { return }
        finished = true
        let session = session
        queue.async { session.stopRunning() }
        dismiss(animated: true) { [onFinish] in onFinish(result) }
    }
}
