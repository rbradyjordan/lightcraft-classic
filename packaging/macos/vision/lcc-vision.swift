// LightCraft Classic: selections from macOS Vision, for the Masking panel's Select Subject / People /
// Background, the People parts (face skin, teeth, eyes, lips, eyebrows, hair) and the adaptive presets.
//
// usage: lcc-vision <mode> <in.rgb> <width> <height> <out.gray> <side>
//   mode: subject | person | faceskin | teeth | sclera | iris | eyes | lips | eyebrows | hair | depth
// depth: the photo's depth map (255 = nearest) from the Core ML model at $LCC_DEPTH_MODEL (Depth Anything V2's
// .mlpackage; compiled once into a .mlmodelc beside it). It runs on this Mac: nothing is sent anywhere.
// Reads width*height*3 bytes of sRGB, writes side*side bytes of coverage (255 = selected) over the
// image stretched to a square. Exit 2: nothing found.
import Foundation
import Vision
import CoreImage
import CoreGraphics
import CoreML

func fail(_ s: String, _ code: Int32) -> Never { FileHandle.standardError.write((s + "\n").data(using: .utf8)!); exit(code) }
let a = CommandLine.arguments
let w = a.count == 7 ? (Int(a[3]) ?? 0) : 0
let h = a.count == 7 ? (Int(a[4]) ?? 0) : 0
let side = a.count == 7 ? (Int(a[6]) ?? 0) : 0
guard a.count == 7, w > 0, h > 0, side > 0, side <= 1024 else {
    fail("usage: lcc-vision <mode> <in.rgb> <width> <height> <out.gray> <side>", 64)
}
let mode = a[1]
guard let rgbData = FileManager.default.contents(atPath: a[2]), rgbData.count == w * h * 3 else { fail("lcc-vision: bad input", 66) }
let rgb = [UInt8](rgbData)
var rgba = [UInt8](repeating: 255, count: w * h * 4)
for i in 0..<(w * h) { rgba[i * 4] = rgb[i * 3]; rgba[i * 4 + 1] = rgb[i * 3 + 1]; rgba[i * 4 + 2] = rgb[i * 3 + 2] }
let srgb = CGColorSpace(name: CGColorSpace.sRGB)!
guard let provider = CGDataProvider(data: Data(rgba) as CFData),
      let cg = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4, space: srgb,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: provider, decode: nil,
                       shouldInterpolate: false, intent: .defaultIntent) else { fail("lcc-vision: bad image", 66) }
let handler = VNImageRequestHandler(cgImage: cg, options: [:])
let ctx = CIContext(options: [.workingColorSpace: NSNull(), .outputColorSpace: NSNull()])

/// `m` stretched to `ow` x `oh` bytes, top row first.
func bytes(_ m: CIImage, _ ow: Int, _ oh: Int) -> [UInt8] {
    var m = m.transformed(by: CGAffineTransform(translationX: -m.extent.minX, y: -m.extent.minY))
    m = m.transformed(by: CGAffineTransform(scaleX: CGFloat(ow) / m.extent.width, y: CGFloat(oh) / m.extent.height))
    var out = [UInt8](repeating: 0, count: ow * oh)
    ctx.render(m, toBitmap: &out, rowBytes: ow, bounds: CGRect(x: 0, y: 0, width: ow, height: oh), format: .L8, colorSpace: nil)
    return out
}

func personMask() throws -> CIImage? {
    let r = VNGeneratePersonSegmentationRequest()
    r.qualityLevel = .accurate
    r.outputPixelFormat = kCVPixelFormatType_OneComponent8
    try handler.perform([r])
    return r.results?.first.map { CIImage(cvPixelBuffer: $0.pixelBuffer) }
}

/// A grey canvas the size of the photo; landmark coordinates (origin bottom-left) draw upright.
final class Canvas {
    let c: CGContext
    init() {
        c = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(),
                      bitmapInfo: CGImageAlphaInfo.none.rawValue)!
        c.setFillColor(gray: 0, alpha: 1)
        c.fill(CGRect(x: 0, y: 0, width: w, height: h))
    }
    func fill(_ pts: [CGPoint], _ v: CGFloat = 1) {
        guard pts.count >= 3 else { return }
        c.setFillColor(gray: v, alpha: 1)
        c.beginPath(); c.addLines(between: pts); c.closePath(); c.fillPath()
    }
    func stroke(_ pts: [CGPoint], _ width: CGFloat, _ v: CGFloat) {
        guard pts.count >= 2 else { return }
        c.setStrokeColor(gray: v, alpha: 1); c.setLineWidth(width); c.setLineJoin(.round)
        c.beginPath(); c.addLines(between: pts); c.closePath(); c.strokePath()
    }
    func disc(_ p: CGPoint, _ r: CGFloat, _ v: CGFloat = 1) {
        c.setFillColor(gray: v, alpha: 1)
        c.fillEllipse(in: CGRect(x: p.x - r, y: p.y - r, width: 2 * r, height: 2 * r))
    }
    var data: [UInt8] {
        let p = c.data!.bindMemory(to: UInt8.self, capacity: w * h)
        return Array(UnsafeBufferPointer(start: p, count: w * h))
    }
}

func lum(_ i: Int) -> Double { 0.299 * Double(rgb[i * 3]) + 0.587 * Double(rgb[i * 3 + 1]) + 0.114 * Double(rgb[i * 3 + 2]) }
func sat(_ i: Int) -> Double {
    let (r, g, b) = (Double(rgb[i * 3]), Double(rgb[i * 3 + 1]), Double(rgb[i * 3 + 2]))
    let mx = max(r, g, b)
    return mx < 1 ? 0 : (mx - min(r, g, b)) / mx
}
func median(_ v: [Double]) -> Double { v.isEmpty ? 0 : v.sorted()[v.count / 2] }
func width(_ pts: [CGPoint]) -> CGFloat { (pts.map(\.x).max() ?? 0) - (pts.map(\.x).min() ?? 0) }
func centre(_ pts: [CGPoint]) -> CGPoint {
    CGPoint(x: pts.map(\.x).reduce(0, +) / CGFloat(max(pts.count, 1)), y: pts.map(\.y).reduce(0, +) / CGFloat(max(pts.count, 1)))
}

/// The face outline: the jaw line closed over the forehead with half an ellipse.
func faceOutline(_ jaw: [CGPoint], _ brows: [CGPoint]) -> [CGPoint] {
    guard let first = jaw.first, let last = jaw.last, jaw.count >= 3 else { return [] }
    let mid = CGPoint(x: (first.x + last.x) / 2, y: (first.y + last.y) / 2)
    let rx = hypot(last.x - first.x, last.y - first.y) / 2
    let chin = jaw.map { hypot($0.x - mid.x, $0.y - mid.y) }.max() ?? rx
    let browTop = brows.map { hypot($0.x - mid.x, $0.y - mid.y) }.max() ?? rx * 0.5
    let ry = max(browTop * 1.55, chin * 0.75)
    let ang = atan2(last.y - first.y, last.x - first.x)
    // which side of the ear-to-ear line the forehead is on: opposite the chin
    let chinPt = jaw[jaw.count / 2]
    let cross = (last.x - first.x) * (chinPt.y - first.y) - (last.y - first.y) * (chinPt.x - first.x)
    let sgn: CGFloat = cross > 0 ? -1 : 1
    var pts = jaw
    for k in 1..<24 {
        let t = CGFloat.pi * CGFloat(k) / 24
        let (ex, ey) = (-rx * cos(t) * -1, sgn * ry * sin(t))
        // from `last` back to `first`
        let lx = rx * cos(t), ly = ey
        _ = ex
        pts.append(CGPoint(x: mid.x + lx * cos(ang) - ly * sin(ang), y: mid.y + lx * sin(ang) + ly * cos(ang)))
    }
    return pts
}

func faceFeature() throws -> [UInt8]? {
    let req = VNDetectFaceLandmarksRequest()
    try handler.perform([req])
    let faces = (req.results ?? []).filter { $0.landmarks != nil }
    guard !faces.isEmpty else { return nil }
    let size = CGSize(width: w, height: h)
    let canvas = Canvas()
    var gate: [(Int) -> Bool] = []
    let needPerson = mode == "faceskin" || mode == "hair"
    let person: [UInt8]? = needPerson ? try personMask().map { bytes($0, w, h) } : nil
    var cov = [UInt8](repeating: 0, count: w * h)
    for f in faces {
        guard let lm = f.landmarks else { continue }
        let pts = { (r: VNFaceLandmarkRegion2D?) -> [CGPoint] in r?.pointsInImage(imageSize: size) ?? [] }
        let (le, re) = (pts(lm.leftEye), pts(lm.rightEye))
        let (lb, rb) = (pts(lm.leftEyebrow), pts(lm.rightEyebrow))
        let (ol, il) = (pts(lm.outerLips), pts(lm.innerLips))
        let jaw = pts(lm.faceContour)
        let one = Canvas()
        let eyeW = max(width(le), width(re), 2)
        switch mode {
        case "eyes": one.fill(le); one.fill(re)
        case "iris", "sclera":
            let irisR = eyeW * 0.27
            let (lp, rp) = (pts(lm.leftPupil).first ?? centre(le), pts(lm.rightPupil).first ?? centre(re))
            if mode == "iris" {
                // the iris disc, kept inside the eye opening
                let disc = Canvas(); disc.disc(lp, irisR); disc.disc(rp, irisR)
                let open = Canvas(); open.fill(le); open.fill(re); open.stroke(le, eyeW * 0.06, 1); open.stroke(re, eyeW * 0.06, 1)
                let (d, o) = (disc.data, open.data)
                for i in 0..<(w * h) { cov[i] = max(cov[i], min(d[i], o[i])) }
                continue
            }
            one.fill(le); one.fill(re); one.disc(lp, irisR * 1.08, 0); one.disc(rp, irisR * 1.08, 0)
        case "lips": one.fill(ol); one.fill(il, 0)
        case "eyebrows": one.fill(lb); one.fill(rb); one.stroke(lb, eyeW * 0.08, 1); one.stroke(rb, eyeW * 0.08, 1)
        case "teeth":
            guard il.count >= 3 else { continue }
            one.fill(il)
            // teeth are brighter and less saturated than the lips around them
            let lipsC = Canvas(); lipsC.fill(ol); lipsC.fill(il, 0)
            let ld = lipsC.data
            var ll: [Double] = [], ls: [Double] = []
            for i in 0..<(w * h) where ld[i] > 127 { ll.append(lum(i)); ls.append(sat(i)) }
            let (ml, ms) = (median(ll), median(ls))
            let d = one.data
            for i in 0..<(w * h) where d[i] > 0 {
                let ok = lum(i) > ml * 1.08 && sat(i) < max(ms * 0.8, 0.12)
                cov[i] = max(cov[i], ok ? d[i] : 0)
            }
            continue
        case "faceskin", "hair":
            let outline = faceOutline(jaw, lb + rb)
            guard !outline.isEmpty else { continue }
            let skin = Canvas(); skin.fill(outline)
            for e in [le, re] { skin.fill(e, 0); skin.stroke(e, eyeW * 0.12, 0) }
            for b in [lb, rb] { skin.fill(b, 0); skin.stroke(b, eyeW * 0.1, 0) }
            skin.fill(ol, 0)
            let sd = skin.data
            // the skin's colour, from the cheeks and nose (the middle of the outline)
            var cr: [Double] = [], cgv: [Double] = [], cl: [Double] = []
            let nose = pts(lm.nose)
            let probe = Canvas(); probe.fill(nose); probe.stroke(nose, eyeW * 0.5, 1)
            let pd = probe.data
            for i in 0..<(w * h) where pd[i] > 127 && sd[i] > 127 {
                let s = Double(rgb[i * 3]) + Double(rgb[i * 3 + 1]) + Double(rgb[i * 3 + 2]) + 1
                cr.append(Double(rgb[i * 3]) / s); cgv.append(Double(rgb[i * 3 + 1]) / s); cl.append(lum(i))
            }
            let (mr, mg, mlum) = (median(cr), median(cgv), median(cl))
            let skinLike = { (i: Int) -> Double in
                let s = Double(rgb[i * 3]) + Double(rgb[i * 3 + 1]) + Double(rgb[i * 3 + 2]) + 1
                let dc = hypot(Double(rgb[i * 3]) / s - mr, Double(rgb[i * 3 + 1]) / s - mg)
                return 1 - min(max((dc - 0.035) / 0.035, 0), 1)
            }
            if mode == "faceskin" {
                for i in 0..<(w * h) where sd[i] > 0 {
                    let p = Double(person?[i] ?? 255) / 255
                    let dark = cr.isEmpty ? 1.0 : min(max((lum(i) - mlum * 0.3) / (mlum * 0.25 + 1), 0), 1)
                    let v = Double(sd[i]) * p * (cr.isEmpty ? 1 : skinLike(i)) * dark
                    cov[i] = max(cov[i], UInt8(v.rounded()))
                }
            } else {
                // hair: the person around and above the face that is not skin-coloured
                guard let person else { continue }
                let bb = VNImageRectForNormalizedRect(f.boundingBox, w, h)
                let grow = bb.insetBy(dx: -bb.width * 0.55, dy: 0)
                // hair is about as dark and as colourful as the eyebrows (a hat or a hood is not)
                let browC = Canvas(); browC.fill(lb); browC.fill(rb); let bd = browC.data
                var bl: [Double] = [], bs: [Double] = []
                for i in 0..<(w * h) where bd[i] > 127 { bl.append(lum(i)); bs.append(sat(i)) }
                let (browL, browS) = (median(bl), median(bs))
                let top = min(CGFloat(h), bb.maxY + bb.height * 0.9)
                let bottom = bb.minY - bb.height * 0.9
                let fd = Canvas(); fd.fill(outline); let fdd = fd.data
                for y in 0..<h {
                    let fy = CGFloat(h - 1 - y)
                    guard fy >= bottom, fy <= top else { continue }
                    for x in max(0, Int(grow.minX))..<min(w, Int(grow.maxX)) {
                        let i = y * w + x
                        guard fdd[i] < 128 else { continue }
                        // (the neck under the chin is shaded skin, not hair)
                        let neck = fy < bb.minY + bb.height * 0.25 && abs(CGFloat(x) - bb.midX) < bb.width * 0.42
                        let below = neck ? 0 : (fy < bb.minY ? Double(max(0, 1 - (bb.minY - fy) / (bb.height * 0.9))) : 1)
                        let notSkin = cr.isEmpty ? 1.0 : 1 - skinLike(i)
                        let darker = cr.isEmpty ? 1.0 : (lum(i) < mlum * 0.92 ? 1.0 : 0.35)
                        let like = bl.isEmpty ? 1.0 : ((lum(i) < browL * 1.6 + 25 && sat(i) < browS + 0.22) ? 1.0 : 0.0)
                        let v = Double(person[i]) * max(notSkin, like * 0.999) * darker * below * like
                        cov[i] = max(cov[i], UInt8(min(v, 255).rounded()))
                    }
                }
            }
            continue
        default: fail("lcc-vision: unknown mode \(mode)", 64)
        }
        let d = one.data
        for i in 0..<(w * h) { cov[i] = max(cov[i], d[i]) }
    }
    _ = gate; _ = canvas
    return cov
}

/// The depth map of the photo, nearest = 255, from the Core ML model the environment names.
func depthMap() throws -> [UInt8] {
    guard let path = ProcessInfo.processInfo.environment["LCC_DEPTH_MODEL"], FileManager.default.fileExists(atPath: path) else {
        fail("lcc-vision: the depth model isn't installed", 69)
    }
    let pack = URL(fileURLWithPath: path)
    let built = pack.deletingPathExtension().appendingPathExtension("mlmodelc")
    if !FileManager.default.fileExists(atPath: built.path) {
        let tmp = try MLModel.compileModel(at: pack)
        _ = try? FileManager.default.removeItem(at: built)
        do { try FileManager.default.moveItem(at: tmp, to: built) } catch { try FileManager.default.copyItem(at: tmp, to: built) }
    }
    let cfg = MLModelConfiguration()
    cfg.computeUnits = .all
    let model = try VNCoreMLModel(for: MLModel(contentsOf: built, configuration: cfg))
    let r = VNCoreMLRequest(model: model)
    r.imageCropAndScaleOption = .scaleFill
    try handler.perform([r])
    var img: CIImage? = nil
    if let o = r.results?.first as? VNPixelBufferObservation {
        img = CIImage(cvPixelBuffer: o.pixelBuffer)
    } else if let o = r.results?.first as? VNCoreMLFeatureValueObservation, let arr = o.featureValue.multiArrayValue {
        // [1, H, W] or [H, W] floats
        let dims = arr.shape.map { $0.intValue }
        let (dh, dw) = (dims[dims.count - 2], dims[dims.count - 1])
        var v = [Float](repeating: 0, count: dw * dh)
        for i in 0..<(dw * dh) { v[i] = arr[i].floatValue }
        let (lo, hi) = (v.min() ?? 0, v.max() ?? 1)
        let g = v.map { UInt8(max(0, min(255, ($0 - lo) / max(hi - lo, 1e-6) * 255))) }
        if let p = CGDataProvider(data: Data(g) as CFData),
           let c = CGImage(width: dw, height: dh, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: dw, space: CGColorSpaceCreateDeviceGray(),
                           bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue), provider: p, decode: nil, shouldInterpolate: true,
                           intent: .defaultIntent) {
            img = CIImage(cgImage: c)
        }
    }
    guard let img else { fail("lcc-vision: the depth model gave no map", 70) }
    // spread what the model gave over the whole 0..255 range
    var d = bytes(img, side, side)
    let (lo, hi) = (Int(d.min() ?? 0), Int(d.max() ?? 255))
    if hi > lo { for i in 0..<d.count { d[i] = UInt8((Int(d[i]) - lo) * 255 / (hi - lo)) } }
    return d
}

var out: [UInt8]
do {
    switch mode {
    case "depth":
        out = try depthMap()
    case "person":
        guard let m = try personMask() else { exit(2) }
        out = bytes(m, side, side)
    case "subject":
        // the foreground of the photo; where Vision sees no foreground (or fails on this photo), the people in it
        let r = VNGenerateForegroundInstanceMaskRequest()
        var subject: CIImage? = nil
        do {
            try handler.perform([r])
            if let o = r.results?.first, !o.allInstances.isEmpty {
                subject = CIImage(cvPixelBuffer: try o.generateScaledMaskForImage(forInstances: o.allInstances, from: handler))
            }
        } catch { subject = nil }
        if let subject {
            out = bytes(subject, side, side)
            if !out.contains(where: { $0 >= 128 }), let m = try personMask() { out = bytes(m, side, side) }
        } else {
            guard let m = try personMask() else { exit(2) }
            out = bytes(m, side, side)
        }
    default:
        guard let cov = try faceFeature() else { exit(2) }
        guard let p = CGDataProvider(data: Data(cov) as CFData),
              let g = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(),
                              bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue), provider: p, decode: nil, shouldInterpolate: true,
                              intent: .defaultIntent) else { exit(2) }
        // a pixel of feather, so small parts keep smooth edges on the stored grid
        let soft = CIImage(cgImage: g).clampedToExtent().applyingGaussianBlur(sigma: Double(max(w, h)) / 700).cropped(to: CGRect(x: 0, y: 0, width: w, height: h))
        out = bytes(soft, side, side)
    }
} catch { fail("lcc-vision: \(error.localizedDescription)", 70) }
guard out.contains(where: { $0 >= 128 }) else { exit(2) }
do { try Data(out).write(to: URL(fileURLWithPath: a[5])) } catch { fail("lcc-vision: \(error.localizedDescription)", 73) }
