import Cocoa

// Keep the signed app read-only. The service owns all user data outside the bundle.
@main
@MainActor
final class Launcher: NSObject, NSApplicationDelegate {
    static func main() {
        let app = NSApplication.shared
        let delegate = Launcher()
        app.setActivationPolicy(.accessory)
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }

    private let service = Process()
    private let output = Pipe()
    private var statusItem: NSStatusItem!
    private var startup = Data()
    private var ready = false
    private var quitting = false
    private let home = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("lan-file-share", isDirectory: true)
    private let port = UInt16(ProcessInfo.processInfo.environment["PORT"] ?? "") ?? 8766
    private var base: String { "http://127.0.0.1:\(port == 0 ? 8766 : port)" }

    func applicationDidFinishLaunching(_ notification: Notification) {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.button?.image = NSImage(systemSymbolName: "folder.badge.gearshape", accessibilityDescription: "LAN File Share")
        if statusItem.button?.image == nil { statusItem.button?.title = "LAN" }
        statusItem.button?.toolTip = "LAN File Share"
        let menu = NSMenu()
        menu.addItem(withTitle: "打开文件管理", action: #selector(openFiles), keyEquivalent: "o").target = self
        menu.addItem(withTitle: "打开 AI 协作板", action: #selector(openBoard), keyEquivalent: "").target = self
        menu.addItem(withTitle: "显示数据目录", action: #selector(showFolder), keyEquivalent: "").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "停止服务并退出", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        statusItem.menu = menu

        do {
            try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
            service.executableURL = Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("lan-file-share")
            service.arguments = ["serve"]
            service.currentDirectoryURL = home
            var env = ProcessInfo.processInfo.environment
            env["LAN_FILE_SHARE_HOME"] = home.path
            env["PORT"] = String(port == 0 ? 8766 : port)
            env["HOST"] = "0.0.0.0"
            env["ALLOW_REMOTE_ADMIN"] = "0"
            service.environment = env
            service.standardOutput = output
            service.standardError = output
            output.fileHandleForReading.readabilityHandler = { [weak self] handle in
                let bytes = handle.availableData
                if bytes.isEmpty {
                    handle.readabilityHandler = nil
                    return
                }
                Task { @MainActor [weak self] in self?.received(bytes) }
            }
            service.terminationHandler = { [weak self] _ in
                Task { @MainActor [weak self] in self?.serviceExited() }
            }
            try service.run()
        } catch {
            showError(error.localizedDescription)
        }
    }

    private func received(_ bytes: Data) {
        guard !ready, !quitting else { return }
        startup.append(bytes)
        // Only open a browser after our child has successfully bound the port.
        if String(decoding: startup, as: UTF8.self).contains(base + "/manage") {
            ready = true
            startup.removeAll()
            openFiles()
        }
    }

    @objc private func openFiles() {
        if ready { NSWorkspace.shared.open(URL(string: base + "/manage")!) }
    }

    @objc private func openBoard() {
        if ready { NSWorkspace.shared.open(URL(string: base + "/agent#manage")!) }
    }

    @objc private func showFolder() { NSWorkspace.shared.open(home) }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        openFiles()
        return true
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard service.isRunning else { return .terminateNow }
        quitting = true
        service.terminate()
        return .terminateLater
    }

    private func serviceExited() {
        if quitting {
            NSApp.reply(toApplicationShouldTerminate: true)
        } else {
            let reason = String(decoding: startup.suffix(800), as: UTF8.self)
            showError(reason.isEmpty ? "请检查端口是否被占用，以及数据目录是否可写。" : reason)
        }
    }

    private func showError(_ detail: String) {
        let alert = NSAlert()
        alert.messageText = "局域网共享服务未运行"
        alert.informativeText = detail
        alert.runModal()
        NSApp.terminate(nil)
    }
}
