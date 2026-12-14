// LightCraft Classic: the launch window. Shown by the app while it starts (apps/lightcraft/src/classic_splash.rs):
// a card with the app's mark, name and a status line on the left and a photograph on the right. Each line read
// from stdin replaces the status; the window fades out and the helper exits when stdin closes.
// Usage: lcc-splash <photo.jpg | folder of photos (one is picked at random)> <icon.icns|png> <version>
import AppKit
import CoreImage

let args = CommandLine.arguments
var photoPath = args.count > 1 ? args[1] : ""
var isDir: ObjCBool = false
if FileManager.default.fileExists(atPath: photoPath, isDirectory: &isDir), isDir.boolValue {
    let photos = ((try? FileManager.default.contentsOfDirectory(atPath: photoPath)) ?? []).filter { $0.lowercased().hasSuffix(".jpg") }
    photoPath = photos.randomElement().map { photoPath + "/" + $0 } ?? ""
}
let iconPath = args.count > 2 ? args[2] : ""
let version = args.count > 3 ? args[3] : ""

let app = NSApplication.shared
app.setActivationPolicy(.accessory)

let size = NSSize(width: 780, height: 448)
let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
window.isOpaque = false
window.backgroundColor = .clear
window.hasShadow = true
window.level = .floating
window.ignoresMouseEvents = true
window.center()

let card = NSView(frame: NSRect(origin: .zero, size: size))
card.wantsLayer = true
// follows the system's light or dark appearance: the same arrangement, a little lighter in light mode
let dark = app.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
let edge: CGFloat = dark ? 0.012 : 0.03
card.layer?.backgroundColor = NSColor(white: edge, alpha: 1).cgColor
card.layer?.cornerRadius = 18
card.layer?.masksToBounds = true
card.layer?.borderWidth = 1
card.layer?.borderColor = NSColor(white: 1, alpha: 0.08).cgColor
let photoImage = NSImage(contentsOfFile: photoPath)?.cgImage(forProposedRect: nil, context: nil, hints: nil)
// the backdrop: the photograph's own colours, blurred until only their arrangement is left and darkened, on the
// left; it falls away to near black on the right and round the photograph's frame
if let cg = photoImage {
    let src = CIImage(cgImage: cg)
    let ci = CIContext()
    let blurred = src.clampedToExtent().applyingFilter("CIGaussianBlur", parameters: [kCIInputRadiusKey: 90.0]).cropped(to: src.extent)
    // bring every photograph's backdrop to about the same depth: a night shot is lifted, a bright one held down
    var px = [UInt8](repeating: 0, count: 4)
    let mean = blurred.applyingFilter("CIAreaAverage", parameters: [kCIInputExtentKey: CIVector(cgRect: src.extent)])
    ci.render(mean, toBitmap: &px, rowBytes: 4, bounds: CGRect(x: 0, y: 0, width: 1, height: 1), format: .RGBA8, colorSpace: CGColorSpace(name: CGColorSpace.sRGB))
    let luma = max(0.02, (0.2126 * Double(px[0]) + 0.7152 * Double(px[1]) + 0.0722 * Double(px[2])) / 255)
    let stops = min(2.6, max(-1.2, log2((dark ? 0.30 : 0.38) / luma)))
    let soft = blurred
        .applyingFilter("CIExposureAdjust", parameters: [kCIInputEVKey: stops])
        .applyingFilter("CIColorControls", parameters: [kCIInputSaturationKey: 1.45, kCIInputBrightnessKey: 0.0, kCIInputContrastKey: 1.0])
        .cropped(to: src.extent)
    if let out = ci.createCGImage(soft, from: src.extent) {
        let back = CALayer()
        back.frame = CGRect(x: -60, y: -60, width: size.width * 0.78 + 60, height: size.height + 120)
        back.contents = out
        back.contentsGravity = .resizeAspectFill
        back.masksToBounds = true
        card.layer?.addSublayer(back)
        let shade = CALayer()
        shade.frame = card.bounds
        shade.backgroundColor = NSColor(white: 0, alpha: dark ? 0.34 : 0.24).cgColor
        card.layer?.addSublayer(shade)
        let fall = CAGradientLayer()
        fall.frame = card.bounds
        fall.startPoint = CGPoint(x: 0, y: 0.5)
        fall.endPoint = CGPoint(x: 1, y: 0.5)
        let k = NSColor(white: edge, alpha: 1)
        fall.colors = [k.withAlphaComponent(0).cgColor, k.withAlphaComponent(0.30).cgColor, k.withAlphaComponent(0.93).cgColor, k.cgColor, k.cgColor]
        fall.locations = [0, 0.14, 0.34, 0.42, 1]
        card.layer?.addSublayer(fall)
        // a soft darkening at the foot, so the small print reads
        let foot = CAGradientLayer()
        foot.frame = CGRect(x: 0, y: 0, width: size.width, height: 120)
        foot.colors = [NSColor(white: 0, alpha: 0.35).cgColor, NSColor(white: 0, alpha: 0).cgColor]
        foot.startPoint = CGPoint(x: 0.5, y: 0)
        foot.endPoint = CGPoint(x: 0.5, y: 1)
        card.layer?.addSublayer(foot)
    }
}
window.contentView = card

func label(_ text: String, _ font: NSFont, _ color: NSColor, _ frame: NSRect) -> NSTextField {
    let l = NSTextField(wrappingLabelWithString: text)
    l.font = font
    l.textColor = color
    l.frame = frame
    l.isSelectable = false
    l.drawsBackground = false
    card.addSubview(l)
    return l
}

let ink = NSColor(white: 0.97, alpha: 1)
let grey = NSColor(white: 1, alpha: 0.72)
let left: CGFloat = 36
let textW: CGFloat = 300

let icon = NSImageView(frame: NSRect(x: left, y: size.height - 36 - 56, width: 56, height: 56))
icon.image = NSImage(contentsOfFile: iconPath)
icon.imageScaling = .scaleProportionallyUpOrDown
card.addSubview(icon)
_ = label("LightCraft\nClassic", .systemFont(ofSize: 21, weight: .semibold), ink, NSRect(x: left + 68, y: size.height - 36 - 58, width: 230, height: 58))
_ = label(
    "Version \(version)\nA personal build of LightCraft, the open-source photo library and raw developer.",
    .systemFont(ofSize: 11), grey, NSRect(x: left, y: size.height - 190, width: textW, height: 64))
let status = label("Starting…", .systemFont(ofSize: 11.5, weight: .medium), ink, NSRect(x: left, y: size.height - 232, width: textW, height: 18))
// the credit follows the photograph: the owner's own (splash/featured, named brady-jordan-*) or Unsplash's
let credit = (photoPath as NSString).lastPathComponent.hasPrefix("brady-jordan") ? "Photograph by Brady Jordan." : "Photographs from Unsplash."
_ = label(
    "\(credit)\nNot an Adobe product.", .systemFont(ofSize: 10), NSColor(white: 1, alpha: 0.5),
    NSRect(x: left, y: 30, width: textW, height: 30))

let photoW: CGFloat = 380
let photo = NSView(frame: NSRect(x: size.width - photoW - 24, y: 24, width: photoW, height: size.height - 48))
photo.wantsLayer = true
photo.layer?.cornerRadius = 10
photo.layer?.masksToBounds = true
photo.layer?.backgroundColor = NSColor(white: 0.12, alpha: 1).cgColor
photo.layer?.borderWidth = 1
photo.layer?.borderColor = NSColor(white: 1, alpha: 0.10).cgColor
if let cg = photoImage {
    // fill the frame, cropping the photo's sides
    photo.layer?.contents = cg
    photo.layer?.contentsGravity = .resizeAspectFill
}
card.addSubview(photo)

window.alphaValue = 0
window.orderFrontRegardless()
NSAnimationContext.runAnimationGroup { c in
    c.duration = 0.18
    window.animator().alphaValue = 1
}

func close() {
    NSAnimationContext.runAnimationGroup({ c in
        c.duration = 0.22
        window.animator().alphaValue = 0
    }, completionHandler: { exit(0) })
}

Thread.detachNewThread {
    while let line = readLine(strippingNewline: true) {
        let text = line.trimmingCharacters(in: .whitespaces)
        if !text.isEmpty {
            DispatchQueue.main.async { status.stringValue = text }
        }
    }
    DispatchQueue.main.async { close() }
}
// never outlive a start that hangs or an app that died without closing the pipe
DispatchQueue.main.asyncAfter(deadline: .now() + 45) { close() }
app.run()
