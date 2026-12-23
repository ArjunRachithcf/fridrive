import Cocoa
import FlutterMacOS

class MainFlutterWindow: NSWindow {
  private var display: FlutterBasicMessageChannel?

  override func awakeFromNib() {
    let flutterViewController = FlutterViewController()
    let windowFrame = self.frame
    self.contentViewController = flutterViewController
    self.setFrame(windowFrame, display: true)
    self.contentMinSize = NSSize(width: 640, height: 480)

    // The window's buttons lie on the navigation, which leaves them room.
    self.styleMask.insert(.fullSizeContentView)
    self.titlebarAppearsTransparent = true
    self.titleVisibility = .hidden

    RegisterGeneratedPlugins(registry: flutterViewController)
    tellDisplay(to: flutterViewController.engine.binaryMessenger)

    super.awakeFromNib()
  }

  /// Tells the app what the accessibility settings ask of the display, when
  /// it asks and at every change, as Flutter's engine does not on macOS.
  private func tellDisplay(to messenger: FlutterBinaryMessenger) {
    let channel = FlutterBasicMessageChannel(
      name: "org.fridrive.app/display",
      binaryMessenger: messenger,
      codec: FlutterStandardMessageCodec.sharedInstance())
    channel.setMessageHandler { _, reply in reply(Self.displayOptions()) }
    NSWorkspace.shared.notificationCenter.addObserver(
      forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: nil, queue: .main
    ) { [weak channel] _ in channel?.sendMessage(Self.displayOptions()) }
    display = channel
  }

  private static func displayOptions() -> [String: Bool] {
    let workspace = NSWorkspace.shared
    return [
      "reduceMotion": workspace.accessibilityDisplayShouldReduceMotion,
      "plain": workspace.accessibilityDisplayShouldReduceTransparency
        || workspace.accessibilityDisplayShouldIncreaseContrast,
    ]
  }
}
