// F4 for macOS: an icon in the menu bar that opens the search window.
// It is a skin over `f4 serve` (see specs/service.md): it starts the f4
// program stored inside the app, learns the port from its first line of
// output, and shows the service's own search page in a web view.

import Cocoa
import ServiceManagement
import UniformTypeIdentifiers
import WebKit

/// The picture: "F4" inside a magnifying glass with a wide lens. For the
/// menu bar it is drawn in black and marked as a template, so the system
/// colors it for light and dark bars.
func glassImage(width: CGFloat, height: CGFloat, lineWidth: CGFloat, color: NSColor) -> NSImage {
    let img = NSImage(size: NSSize(width: width, height: height), flipped: false) { _ in
        let lens = NSRect(x: lineWidth / 2, y: height * 0.22, width: width * 0.78, height: height * 0.78 - lineWidth / 2)
        color.setStroke()
        let ring = NSBezierPath(ovalIn: lens)
        ring.lineWidth = lineWidth
        ring.stroke()
        let k = CGFloat(0.7071)
        let handle = NSBezierPath()
        handle.move(to: NSPoint(x: lens.midX + lens.width / 2 * k + lineWidth * 0.3, y: lens.midY - lens.height / 2 * k - lineWidth * 0.3))
        handle.line(to: NSPoint(x: width - lineWidth, y: lineWidth))
        handle.lineWidth = lineWidth * 1.5
        handle.lineCapStyle = .round
        handle.stroke()
        let text = NSAttributedString(string: "F4", attributes: [
            .font: NSFont.systemFont(ofSize: lens.height * 0.62, weight: .bold),
            .foregroundColor: color,
        ])
        let t = text.size()
        text.draw(at: NSPoint(x: lens.midX - t.width / 2, y: lens.midY - t.height / 2))
        return true
    }
    return img
}

/// Write a picture as a PNG file, `scale` pixels per point.
func writePNG(_ path: String, width: CGFloat, height: CGFloat, scale: CGFloat, draw: () -> Void) {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(width * scale), pixelsHigh: Int(height * scale),
                               bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: width, height: height)
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    draw()
    NSGraphicsContext.current = nil
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: path))
}

let barSize = NSSize(width: 27, height: 17)

/// The search window. It starts file drags itself: macOS starts a drag only
/// from inside a mouse event, and the page's word about which row is under
/// the mouse arrives a moment later, so the page only marks the row ("arm")
/// and the first move of the held mouse after that starts the drag.
final class SearchPanel: NSPanel {
    var armed: String?        // the file under the pressed mouse, from the page
    var downAt = NSPoint.zero
    var startDrag: ((String, NSEvent) -> Void)?

    override func sendEvent(_ e: NSEvent) {
        switch e.type {
        case .leftMouseDown:
            armed = nil
            downAt = e.locationInWindow
        case .leftMouseUp:
            armed = nil
        case .leftMouseDragged:
            if let path = armed, hypot(e.locationInWindow.x - downAt.x, e.locationInWindow.y - downAt.y) > 4 {
                armed = nil
                startDrag?(path, e)
                return
            }
        default:
            break
        }
        super.sendEvent(e)
    }
}

final class App: NSObject, NSApplicationDelegate, NSWindowDelegate, WKNavigationDelegate,
                 WKScriptMessageHandler, NSDraggingSource, NSFilePromiseProviderDelegate {
    var item: NSStatusItem!
    var panel: SearchPanel!
    var web: WKWebView!
    var loading: NSTextField!
    var service: Process?   // nil when we joined a service someone else started
    var base: URL?          // http://127.0.0.1:PORT/
    var pageLoaded = false
    var timer: Timer?
    var dragMoves = false   // Ctrl, Option or Cmd held during the latest move of a drag
    let fileQueue: OperationQueue = { let q = OperationQueue(); q.qualityOfService = .userInitiated; return q }()

    func applicationDidFinishLaunching(_ note: Notification) {
        buildMenu()
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        let img = glassImage(width: barSize.width, height: barSize.height, lineWidth: 1.5, color: .black)
        img.isTemplate = true
        item.button?.image = img
        item.button?.toolTip = "F4: find any file"
        item.button?.target = self
        item.button?.action = #selector(clicked)
        item.button?.sendAction(on: [.leftMouseUp, .rightMouseUp])
        buildPanel()
        startService()

        timer = Timer.scheduledTimer(withTimeInterval: 0.3, repeats: true) { [weak self] _ in self?.poll() }
    }

    /// A program with no Dock icon still needs an Edit menu, or copy, paste
    /// and select-all do not reach the search box.
    func buildMenu() {
        let main = NSMenu()
        let app = NSMenuItem(), edit = NSMenuItem()
        main.addItem(app)
        main.addItem(edit)
        app.submenu = NSMenu()
        app.submenu?.addItem(withTitle: "Quit F4", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let e = NSMenu(title: "Edit")
        e.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        e.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        e.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        e.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        e.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        e.addItem(withTitle: "Close", action: #selector(hide), keyEquivalent: "w")
        edit.submenu = e
        NSApp.mainMenu = main
    }

    func buildPanel() {
        panel = SearchPanel(contentRect: NSRect(x: 0, y: 0, width: 900, height: 560),
                        styleMask: [.titled, .resizable, .fullSizeContentView],
                        backing: .buffered, defer: false)
        panel.titleVisibility = .hidden
        panel.titlebarAppearsTransparent = true
        for b in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
            panel.standardWindowButton(b)?.isHidden = true
        }
        panel.isMovableByWindowBackground = false
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary]
        panel.delegate = self
        panel.startDrag = { [weak self] path, e in self?.drag(path, e) }
        panel.minSize = NSSize(width: 480, height: 240)
        panel.setFrameAutosaveName("F4Search")

        let box = panel.contentView!
        // The page asks for what a web page cannot do: put a real file on the
        // clipboard, or drag one out to Finder (see "f4" in src/ui.html).
        let cfg = WKWebViewConfiguration()
        cfg.userContentController.add(self, name: "f4")
        web = WKWebView(frame: box.bounds, configuration: cfg)
        web.autoresizingMask = [.width, .height]
        web.navigationDelegate = self
        web.isHidden = true
        box.addSubview(web)

        loading = NSTextField(labelWithString: "Loading...")
        loading.font = .systemFont(ofSize: 22, weight: .medium)
        loading.textColor = .secondaryLabelColor
        loading.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(loading)
        NSLayoutConstraint.activate([
            loading.centerXAnchor.constraint(equalTo: box.centerXAnchor),
            loading.centerYAnchor.constraint(equalTo: box.centerYAnchor),
        ])
    }

    /// Start the f4 program inside the app. Its first line of output says
    /// which port it answers on. If a service is already running, f4 prints
    /// that one's line and ends, and we use it without owning it.
    func startService() {
        let exe = Bundle.main.url(forResource: "f4", withExtension: nil)
            ?? Bundle.main.bundleURL.appendingPathComponent("Contents/Resources/f4")
        let p = Process()
        p.executableURL = exe
        p.arguments = ["serve"]
        let out = Pipe()
        p.standardOutput = out
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        do { try p.run() } catch {
            fail("Cannot start the f4 program: \(error.localizedDescription)")
            return
        }
        service = p
        DispatchQueue.global().async {
            var data = Data()
            let h = out.fileHandleForReading
            while !data.contains(10) {
                let d = h.availableData
                if d.isEmpty { break }
                data.append(d)
            }
            let line = data.split(separator: 10).first.map { Data($0) } ?? Data()
            let v = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any]
            let port = v?["port"] as? Int
            let pid = v?["pid"] as? Int
            DispatchQueue.main.async {
                guard let port else {
                    self.fail("The f4 program did not start.")
                    return
                }
                if pid != Int(p.processIdentifier) { self.service = nil }
                self.base = URL(string: "http://127.0.0.1:\(port)/")
            }
        }
    }

    func fail(_ text: String) {
        loading.stringValue = text
        loading.textColor = .systemRed
    }

    /// Until the first disk has been read there is nothing to search, so the
    /// window says "Loading...". Then the search page takes over.
    func poll() {
        guard let base, !pageLoaded else { return }
        var req = URLRequest(url: base.appendingPathComponent("status"))
        req.timeoutInterval = 2
        URLSession.shared.dataTask(with: req) { data, _, _ in
            guard let data,
                  let v = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
                  let n = v["entries"] as? Int, n > 0 else { return }
            DispatchQueue.main.async {
                guard !self.pageLoaded else { return }
                self.pageLoaded = true
                self.timer?.invalidate()
                self.web.load(URLRequest(url: base))
            }
        }.resume()
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        loading.isHidden = true
        web.isHidden = false
        if panel.isVisible { focusSearch() }
    }

    func focusSearch() {
        panel.makeFirstResponder(web)
        web.evaluateJavaScript("var q=document.getElementById('q'); if(q){q.focus(); q.select();}")
    }

    @objc func clicked() {
        if NSApp.currentEvent?.type == .rightMouseUp || NSApp.currentEvent?.modifierFlags.contains(.control) == true {
            showMenu()
        } else if panel.isVisible {
            hide()
        } else {
            show()
        }
    }

    func show() {
        // Under the menu bar icon, kept inside the screen.
        if let b = item.button, let w = b.window, let screen = w.screen ?? NSScreen.main {
            let at = w.convertToScreen(b.convert(b.bounds, to: nil))
            var f = panel.frame
            let v = screen.visibleFrame
            f.origin.x = min(max(at.midX - f.width / 2, v.minX + 8), v.maxX - f.width - 8)
            f.origin.y = at.minY - f.height - 6
            panel.setFrame(f, display: true)
        }
        NSApp.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
        if pageLoaded { focusSearch() }
    }

    @objc func hide() {
        panel.orderOut(nil)
    }

    /// Like Spotlight: the window goes away when you click elsewhere.
    func windowDidResignKey(_ note: Notification) {
        hide()
    }

    func showMenu() {
        let m = NSMenu()
        let login = NSMenuItem(title: "Start at Login", action: #selector(toggleLogin), keyEquivalent: "")
        login.target = self
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        m.addItem(login)
        m.addItem(.separator())
        m.addItem(withTitle: "Quit F4", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item.menu = m
        item.button?.performClick(nil)
        item.menu = nil
    }

    @objc func toggleLogin() {
        do {
            if SMAppService.mainApp.status == .enabled {
                try SMAppService.mainApp.unregister()
            } else {
                try SMAppService.mainApp.register()
            }
        } catch {
            let a = NSAlert()
            a.messageText = "Could not change Start at Login"
            a.informativeText = error.localizedDescription
            a.runModal()
        }
    }

    /// Messages from the search page: {op: "copy" | "cut" | "arm", path}.
    /// Copy and cut put the file itself on the clipboard, so Cmd-V in a
    /// Finder folder pastes a copy, and Option-Cmd-V moves it (Finder has no
    /// cut of its own: a cut finishes with its move-here paste).
    func userContentController(_ c: WKUserContentController, didReceive m: WKScriptMessage) {
        guard let v = m.body as? [String: Any], let op = v["op"] as? String,
              let path = v["path"] as? String, FileManager.default.fileExists(atPath: path) else { return }
        let url = URL(fileURLWithPath: path)
        if op == "copy" || op == "cut" {
            let pb = NSPasteboard.general
            pb.clearContents()
            pb.writeObjects([url as NSURL])
        } else if op == "arm", NSEvent.pressedMouseButtons & 1 == 1 {
            panel.armed = path
        }
    }

    /// A drag hands out a promise of the file, not the file itself: the
    /// folder it is dropped on asks F4 to put it there, and F4 copies it, or
    /// moves it when Ctrl, Option or Cmd is held at the drop. (Handed the file
    /// itself, Finder would move it within a disk and copy it to another.)
    func drag(_ path: String, _ e: NSEvent) {
        let url = URL(fileURLWithPath: path)
        var dir: ObjCBool = false
        FileManager.default.fileExists(atPath: path, isDirectory: &dir)
        let type = dir.boolValue ? UTType.folder : (UTType(filenameExtension: url.pathExtension) ?? .data)
        let promise = NSFilePromiseProvider(fileType: type.identifier, delegate: self)
        promise.userInfo = path
        dragMoves = false
        let item = NSDraggingItem(pasteboardWriter: promise)
        let icon = NSWorkspace.shared.icon(forFile: path)
        icon.size = NSSize(width: 32, height: 32)
        let at = web.convert(e.locationInWindow, from: nil)
        item.setDraggingFrame(NSRect(x: at.x - 16, y: at.y - 16, width: 32, height: 32), contents: icon)
        web.beginDraggingSession(with: [item], event: e, source: self)
    }

    func draggingSession(_ s: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        context == .outsideApplication ? [.copy, .move, .generic] : []
    }

    static let moveKeys: NSEvent.ModifierFlags = [.control, .option, .command]

    func draggingSession(_ s: NSDraggingSession, movedTo p: NSPoint) {
        dragMoves = !NSEvent.modifierFlags.intersection(App.moveKeys).isEmpty
    }

    /// A moved file is no longer where the list says: search again.
    func draggingSession(_ s: NSDraggingSession, endedAt p: NSPoint, operation: NSDragOperation) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
            self.web.evaluateJavaScript("typeof run === 'function' && run(false)")
        }
    }

    func filePromiseProvider(_ p: NSFilePromiseProvider, fileNameForType fileType: String) -> String {
        URL(fileURLWithPath: p.userInfo as? String ?? "file").lastPathComponent
    }

    func operationQueue(for p: NSFilePromiseProvider) -> OperationQueue { fileQueue }

    /// Put the file where it was dropped. A name already taken there gets
    /// " 2", " 3" ... before its extension, as Finder does.
    func filePromiseProvider(_ p: NSFilePromiseProvider, writePromiseTo dest: URL, completionHandler done: @escaping (Error?) -> Void) {
        guard let path = p.userInfo as? String else { done(CocoaError(.fileNoSuchFile)); return }
        let move = dragMoves || !NSEvent.modifierFlags.intersection(App.moveKeys).isEmpty
        let src = URL(fileURLWithPath: path)
        let fm = FileManager.default
        var to = dest
        let stem = dest.deletingPathExtension().lastPathComponent, ext = dest.pathExtension
        var n = 2
        while fm.fileExists(atPath: to.path) {
            if to.standardizedFileURL == src.standardizedFileURL { done(nil); return } // dropped where it already is
            to = dest.deletingLastPathComponent().appendingPathComponent(ext.isEmpty ? "\(stem) \(n)" : "\(stem) \(n).\(ext)")
            n += 1
        }
        do {
            if move { try fm.moveItem(at: src, to: to) } else { try fm.copyItem(at: src, to: to) }
            done(nil)
        } catch {
            done(error)
        }
    }

    /// Ctrl-C, sent to the service we started, makes it save the index and end.
    func applicationWillTerminate(_ note: Notification) {
        guard let p = service, p.isRunning else { return }
        p.interrupt()
        let until = Date().addingTimeInterval(5)
        while p.isRunning && Date() < until { usleep(50_000) }
        // Busy with a long disk read: end it anyway. The index is saved
        // every few seconds while running, so little is lost.
        if p.isRunning { kill(p.processIdentifier, SIGKILL) }
    }
}

// `F4 --icon FILE.png` writes the app icon and ends (used by mac/build.py).
// `F4 --bar FILE.png` writes the menu bar picture, enlarged, for a look.
if CommandLine.arguments.count == 3 && CommandLine.arguments[1] == "--icon" {
    writePNG(CommandLine.arguments[2], width: 1024, height: 1024, scale: 1) {
        // The usual macOS shape: a rounded square with a margin around it.
        let tile = NSRect(x: 100, y: 100, width: 824, height: 824)
        let shape = NSBezierPath(roundedRect: tile, xRadius: 185, yRadius: 185)
        NSGradient(starting: NSColor(red: 0.16, green: 0.50, blue: 1.0, alpha: 1),
                   ending: NSColor(red: 0.04, green: 0.22, blue: 0.62, alpha: 1))!.draw(in: shape, angle: -90)
        glassImage(width: 660, height: 480, lineWidth: 40, color: .white).draw(in: NSRect(x: 182, y: 262, width: 660, height: 480))
    }
    exit(0)
}
if CommandLine.arguments.count == 3 && CommandLine.arguments[1] == "--bar" {
    writePNG(CommandLine.arguments[2], width: barSize.width + 6, height: barSize.height + 6, scale: 8) {
        NSColor.white.setFill()
        NSRect(x: 0, y: 0, width: barSize.width + 6, height: barSize.height + 6).fill()
        glassImage(width: barSize.width, height: barSize.height, lineWidth: 1.5, color: .black)
            .draw(in: NSRect(x: 3, y: 3, width: barSize.width, height: barSize.height))
    }
    exit(0)
}

let app = NSApplication.shared
let delegate = App()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
