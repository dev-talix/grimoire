import AVFoundation
import UIKit

/// A full-screen QR scanner with a dimmed viewfinder mask, readable prompt capsule, torch toggle, and native cancel button.
final class ScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "dev.talix.grimoire.scanner")
    private let onFinish: (Result<String, Error>) -> Void
    private var finished = false
    private var setupError: String?
    private let maskLayer = CAShapeLayer()
    private let frameLayer = CAShapeLayer()
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var metadataOutput: AVCaptureMetadataOutput?
    private var torchButton: UIButton?
    private var statusLabel: UILabel?
    private var torchOn = false

    /// Matches Grimoire's Tyrian accent across light and dark appearances.
    private static let accent = UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0x9b / 255, green: 0x7b / 255, blue: 0xff / 255, alpha: 1)
            : UIColor(red: 0x6a / 255, green: 0x48 / 255, blue: 0xe0 / 255, alpha: 1)
    }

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
        previewLayer = preview

        // Dimmed overlay outside the centered viewfinder cutout.
        maskLayer.fillRule = .evenOdd
        maskLayer.fillColor = UIColor.black.withAlphaComponent(0.54).cgColor
        view.layer.addSublayer(maskLayer)

        frameLayer.fillColor = UIColor.clear.cgColor
        frameLayer.strokeColor = UIColor.white.withAlphaComponent(0.9).cgColor
        frameLayer.lineWidth = 2.5
        view.layer.addSublayer(frameLayer)

        // Frosted dark pill keeps white instructions legible over bright camera frames.
        let pill = UIVisualEffectView(effect: UIBlurEffect(style: .systemUltraThinMaterialDark))
        pill.layer.cornerRadius = 16
        pill.clipsToBounds = true

        let title = UILabel()
        title.text = "Scan the pairing code on your Mac"
        title.textColor = .white
        title.font = .preferredFont(forTextStyle: .headline)
        title.adjustsFontForContentSizeCategory = true
        title.textAlignment = .center
        title.numberOfLines = 0
        title.translatesAutoresizingMaskIntoConstraints = false
        pill.contentView.addSubview(title)
        NSLayoutConstraint.activate([
            title.topAnchor.constraint(equalTo: pill.contentView.topAnchor, constant: 12),
            title.bottomAnchor.constraint(equalTo: pill.contentView.bottomAnchor, constant: -12),
            title.leadingAnchor.constraint(equalTo: pill.contentView.leadingAnchor, constant: 18),
            title.trailingAnchor.constraint(equalTo: pill.contentView.trailingAnchor, constant: -18),
        ])

        let status = UILabel()
        status.textColor = .white
        status.font = .preferredFont(forTextStyle: .footnote)
        status.adjustsFontForContentSizeCategory = true
        status.textAlignment = .center
        status.numberOfLines = 2
        status.isHidden = true
        statusLabel = status

        // Translucent dark material capsule follows native iOS camera chrome.
        var cancelConfig = UIButton.Configuration.filled()
        cancelConfig.title = "Cancel"
        cancelConfig.baseBackgroundColor = UIColor.black.withAlphaComponent(0.62)
        cancelConfig.baseForegroundColor = .white
        cancelConfig.background.strokeColor = UIColor.white.withAlphaComponent(0.24)
        cancelConfig.background.strokeWidth = 1
        cancelConfig.cornerStyle = .capsule
        cancelConfig.contentInsets = NSDirectionalEdgeInsets(top: 12, leading: 28, bottom: 12, trailing: 28)
        let cancel = UIButton(configuration: cancelConfig, primaryAction: UIAction { [weak self] _ in
            self?.finish(.failure(BridgeError("Scanning was cancelled.")))
        })

        var torchConfig = UIButton.Configuration.filled()
        torchConfig.image = UIImage(systemName: "flashlight.off.fill")
        torchConfig.baseBackgroundColor = UIColor.black.withAlphaComponent(0.62)
        torchConfig.baseForegroundColor = .white
        torchConfig.background.strokeColor = UIColor.white.withAlphaComponent(0.24)
        torchConfig.background.strokeWidth = 1
        torchConfig.cornerStyle = .capsule
        let torch = UIButton(configuration: torchConfig, primaryAction: UIAction { [weak self] _ in
            self?.toggleTorch()
        })
        torch.accessibilityLabel = "Toggle flashlight"
        torchButton = torch

        for subview in [pill, status, cancel, torch] as [UIView] {
            subview.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(subview)
        }
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            pill.topAnchor.constraint(equalTo: guide.topAnchor, constant: 20),
            pill.leadingAnchor.constraint(greaterThanOrEqualTo: guide.leadingAnchor, constant: 20),
            pill.trailingAnchor.constraint(lessThanOrEqualTo: guide.trailingAnchor, constant: -20),
            pill.centerXAnchor.constraint(equalTo: guide.centerXAnchor),
            status.bottomAnchor.constraint(equalTo: cancel.topAnchor, constant: -14),
            status.leadingAnchor.constraint(equalTo: guide.leadingAnchor, constant: 24),
            status.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -24),
            cancel.bottomAnchor.constraint(equalTo: guide.bottomAnchor, constant: -24),
            cancel.centerXAnchor.constraint(equalTo: guide.centerXAnchor),
            cancel.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
            torch.centerYAnchor.constraint(equalTo: cancel.centerYAnchor),
            torch.trailingAnchor.constraint(equalTo: guide.trailingAnchor, constant: -24),
            torch.widthAnchor.constraint(equalToConstant: 44),
            torch.heightAnchor.constraint(equalToConstant: 44),
        ])

        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device), session.canAddInput(input)
        else { return setupError = "The camera couldn't start." }
        torch.isHidden = !device.hasTorch
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else { return setupError = "The camera couldn't start." }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        guard output.availableMetadataObjectTypes.contains(.qr) else { return setupError = "This camera can't read QR codes." }
        output.metadataObjectTypes = [.qr]
        metadataOutput = output
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        // Dismissing before the presentation finishes would be ignored, so setup errors wait until now.
        if let setupError { finish(.failure(BridgeError(setupError))) }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
        let side = min(view.bounds.width, view.bounds.height) * 0.66
        let cutout = CGRect(
            x: (view.bounds.width - side) / 2,
            y: (view.bounds.height - side) / 2,
            width: side,
            height: side
        )
        let overlayPath = UIBezierPath(rect: view.bounds)
        overlayPath.append(UIBezierPath(roundedRect: cutout, cornerRadius: 20))
        maskLayer.frame = view.bounds
        maskLayer.path = overlayPath.cgPath
        frameLayer.frame = view.bounds
        frameLayer.path = UIBezierPath(roundedRect: cutout, cornerRadius: 20).cgPath
        if let preview = previewLayer, let output = metadataOutput, !view.bounds.isEmpty {
            let rect = preview.metadataOutputRectConverted(fromLayerRect: cutout)
            if !rect.isEmpty { output.rectOfInterest = rect }
        }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        let session = session
        // startRunning blocks, so it stays off the main thread.
        queue.async { if !session.isRunning, !session.inputs.isEmpty { session.startRunning() } }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        setTorch(false, feedback: false)
        let session = session
        queue.async { session.stopRunning() }
    }

    private func toggleTorch() {
        setTorch(!torchOn, feedback: true)
    }

    private func setTorch(_ on: Bool, feedback: Bool) {
        guard on != torchOn || on else { return }
        guard let device = AVCaptureDevice.default(for: .video), device.hasTorch else { return }
        do {
            try device.lockForConfiguration()
            device.torchMode = on ? .on : .off
            device.unlockForConfiguration()
            torchOn = on
            statusLabel?.isHidden = true
            var config = torchButton?.configuration
            config?.image = UIImage(systemName: on ? "flashlight.on.fill" : "flashlight.off.fill")
            config?.baseBackgroundColor = on ? Self.accent : UIColor.black.withAlphaComponent(0.62)
            torchButton?.configuration = config
            if feedback { UIImpactFeedbackGenerator(style: .light).impactOccurred() }
        } catch {
            if on { showStatus("Flashlight isn't available right now.") }
        }
    }

    private func showStatus(_ text: String) {
        statusLabel?.text = text
        statusLabel?.isHidden = false
    }

    /// Matches src/phone/pairing.ts and MacAddress.swift: canonical Tailscale origin + 8-character pairing code.
    private static func looksLikePairing(_ raw: String) -> Bool {
        guard let data = raw.data(using: .utf8),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let origin = json["origin"] as? String,
              let code = json["code"] as? String, code.count == 8,
              code.allSatisfy({ "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains($0) })
        else { return false }
        let trimmed = origin.trimmingCharacters(in: .whitespacesAndNewlines)
        var normalized = trimmed.hasPrefix("http://") ? trimmed : "http://" + trimmed
        if normalized.hasSuffix("/") { normalized = String(normalized.dropLast()) }
        if !normalized.hasSuffix(":\(MacAddress.port)") { normalized += ":\(MacAddress.port)" }
        return MacAddress(origin: normalized) != nil
    }

    nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let value = objects.lazy.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }.first
        // The delegate queue is main.
        MainActor.assumeIsolated {
            guard !finished, let value else { return }
            guard Self.looksLikePairing(value) else {
                showStatus("Point the camera at the Grimoire pairing code on your Mac.")
                return
            }
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            finish(.success(value))
        }
    }

    private func finish(_ result: Result<String, Error>) {
        guard !finished else { return }
        finished = true
        setTorch(false, feedback: false)
        let session = session
        queue.async { session.stopRunning() }
        dismiss(animated: true) { [onFinish] in onFinish(result) }
    }
}
