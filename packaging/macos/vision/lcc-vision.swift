// LightCraft Classic: selections from macOS Vision, for the Masking panel's Select Subject / People /
// Background, the People parts (face skin, teeth, eyes, lips, eyebrows, hair) and the adaptive presets.
//
// usage: lcc-vision <mode> <in.rgb> <width> <height> <out.gray> <side>
//        lcc-vision serve   (the same requests one per line on stdin, the models kept loaded: see `serving`; mode
//                            `warm` loads Vision's models on a small picture and answers 2)
//   mode: subject | people | persons | person | faceskin | teeth | sclera | iris | eyes | lips | eyebrows | hair | body | depth
// body: four planes of side*side bytes one after the other, for Body Skin and Clothes (worked out by the engine,
// crates/engine/src/classic_body.rs): the face skin, the face outlines (eyes, brows, mouth and teeth inside them), the
// hair, and Vision's person segmentation. Exit 2 only when there is neither a face nor a person.
// depth: the photo's depth map (255 = nearest) from the Core ML model at $LCC_DEPTH_MODEL (Depth Anything V2's
// .mlpackage; compiled once into a .mlmodelc beside it). It runs on this Mac: nothing is sent anywhere.
// Reads width*height*3 bytes of sRGB, writes side*side bytes of coverage (255 = selected) over the
// image stretched to a square. Exit 2: nothing found.
// people: a report of its own instead (faces, poses, a person instance per face from a crop round it, the whole frame's
// instances and person segmentation at `side`); see peopleReport() and crates/engine/src/classic_people.rs.
import Foundation
import Vision
import CoreImage
import CoreGraphics
import CoreML

/// `lcc-vision serve`: requests one per line on stdin, each the six arguments above (and the depth model's path, or
/// nothing) separated by tabs, each answered with a line on stdout: 0 (written) or 2 (nothing found). Vision's models
/// stay loaded from one request to the next. A failure answers its code and message (`70\tmessage`) and ends the helper.
let serving = CommandLine.arguments.count == 2 && CommandLine.arguments[1] == "serve"

func fail(_ s: String, _ code: Int32) -> Never {
    if serving {
        print("\(code)\t\(s.replacingOccurrences(of: "\n", with: " "))")
        fflush(stdout)
    } else {
        FileHandle.standardError.write((s + "\n").data(using: .utf8)!)
    }
    exit(code)
}
/// The request's arguments (`begin`).
var a = CommandLine.arguments
var w = 0
var h = 0
var side = 0
var mode = ""
/// The depth model's `.mlpackage` (`$LCC_DEPTH_MODEL`, or the request's).
var depthModelPath = ProcessInfo.processInfo.environment["LCC_DEPTH_MODEL"]
/// The picture the face parts are worked out on: the one given, or its lifted copy (`liftForFaces`).
var rgb: [UInt8] = []
let srgb = CGColorSpace(name: CGColorSpace.sRGB)!
func image(_ px: [UInt8]) -> CGImage? {
    var rgba = [UInt8](repeating: 255, count: w * h * 4)
    for i in 0..<(w * h) { rgba[i * 4] = px[i * 3]; rgba[i * 4 + 1] = px[i * 3 + 1]; rgba[i * 4 + 2] = px[i * 3 + 2] }
    guard let provider = CGDataProvider(data: Data(rgba) as CFData) else { return nil }
    return CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4, space: srgb,
                   bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: provider, decode: nil,
                   shouldInterpolate: false, intent: .defaultIntent)
}
var cg: CGImage!
var handler: VNImageRequestHandler!
let ctx = CIContext(options: [.workingColorSpace: NSNull(), .outputColorSpace: NSNull()])

/// A dark picture with its tones spread out, for Vision's face finder, which misses faces in a low-key frame: the 1st
/// to 99th percentile of luminance over 3 %..97 %, with a gamma that lifts the median to about 45 % (never darker).
/// `nil` when the picture isn't dark enough to need it.
func lifted(_ px: [UInt8]) -> [UInt8]? {
    var hist = [Int](repeating: 0, count: 256)
    for i in 0..<(w * h) {
        hist[min(255, Int(0.299 * Double(px[i * 3]) + 0.587 * Double(px[i * 3 + 1]) + 0.114 * Double(px[i * 3 + 2])))] += 1
    }
    let at = { (q: Double) -> Double in
        var n = 0
        for v in 0..<256 { n += hist[v]; if Double(n) >= q * Double(w * h) { return Double(v) / 255 } }
        return 1
    }
    let (lo, med) = (at(0.01), at(0.5))
    let hi = max(at(0.99), lo + 0.05)
    let m = min(max((med - lo) / (hi - lo), 1e-3), 0.999)
    let g = min(max(log((0.45 - 0.03) / 0.94) / log(m), 0.35), 1)
    guard g < 0.9 else { return nil }
    let lut = (0..<256).map { v -> UInt8 in
        let y = 0.03 + 0.94 * pow(min(max((Double(v) / 255 - lo) / (hi - lo), 0), 1), g)
        return UInt8(min(255, (y * 255).rounded()))
    }
    return px.map { lut[Int($0)] }
}

/// When Vision finds no face in the picture, the face parts are worked out on its lifted copy, if Vision finds a face
/// there: returns whether it switched.
func liftForFaces() -> Bool {
    guard let up = lifted(rgb), let c = image(up) else { return false }
    let hh = VNImageRequestHandler(cgImage: c, options: [:])
    let probe = VNDetectFaceRectanglesRequest()
    guard (try? hh.perform([probe])) != nil, !(probe.results ?? []).isEmpty else { return false }
    (rgb, cg, handler) = (up, c, hh)
    return true
}

/// `m` stretched to `ow` x `oh` bytes, top row first.
func bytes(_ m: CIImage, _ ow: Int, _ oh: Int) -> [UInt8] {
    var m = m.transformed(by: CGAffineTransform(translationX: -m.extent.minX, y: -m.extent.minY))
    m = m.transformed(by: CGAffineTransform(scaleX: CGFloat(ow) / m.extent.width, y: CGFloat(oh) / m.extent.height))
    var out = [UInt8](repeating: 0, count: ow * oh)
    ctx.render(m, toBitmap: &out, rowBytes: ow, bounds: CGRect(x: 0, y: 0, width: ow, height: oh), format: .L8, colorSpace: nil)
    return out
}

/// The last person segmentation and the picture it was made on (`body` asks for it twice).
var personMade: (VNImageRequestHandler, CIImage?)? = nil
func personMask() throws -> CIImage? {
    if let (on, m) = personMade, on === handler { return m }
    let r = VNGeneratePersonSegmentationRequest()
    r.qualityLevel = .accurate
    r.outputPixelFormat = kCVPixelFormatType_OneComponent8
    try handler.perform([r])
    let m = r.results?.first.map { CIImage(cvPixelBuffer: $0.pixelBuffer) }
    personMade = (handler, m)
    return m
}

/// The people of the photo one at a time (Vision's person instances: at most four), from left to right.
func personInstances() throws -> [CIImage] {
    let r = VNGeneratePersonInstanceMaskRequest()
    try handler.perform([r])
    guard let o = r.results?.first else { return [] }
    var found: [(Double, CIImage)] = []
    for i in o.allInstances {
        let m = CIImage(cvPixelBuffer: try o.generateScaledMaskForImage(forInstances: IndexSet(integer: i), from: handler))
        let small = bytes(m, 64, 64)
        var (sum, sx) = (0.0, 0.0)
        for k in 0..<small.count where small[k] >= 128 { sum += 1; sx += Double(k % 64) }
        // (a speck is not a person)
        if sum >= 6 { found.append((sx / sum, m)) }
    }
    return found.sorted { $0.0 < $1.0 }.map(\.1)
}

/// Where each person's face is, for their picture in the People panel: x, y, width, height in 0..255 of the frame,
/// top-left origin. A person whose face Vision doesn't find gets the top of their own outline.
func faceBoxes(_ people: [CIImage]) throws -> [[UInt8]] {
    let req = VNDetectFaceRectanglesRequest()
    try handler.perform([req])
    var faces = (req.results ?? []).map(\.boundingBox)
    var out: [[UInt8]] = []
    for m in people {
        let small = bytes(m, 64, 64)
        var best: (Int, Int)? = nil
        for (k, f) in faces.enumerated() {
            let (cx, cy) = (Int((f.midX * 64).rounded(.down)), Int(((1 - f.midY) * 64).rounded(.down)))
            guard cx >= 0, cx < 64, cy >= 0, cy < 64 else { continue }
            let v = Int(small[cy * 64 + cx])
            if v >= 96, v > (best?.1 ?? 0) { best = (k, v) }
        }
        var box: CGRect
        if let (k, _) = best {
            let f = faces.remove(at: k)
            // a little room round the face, square
            let s = max(f.width * CGFloat(w), f.height * CGFloat(h)) * 1.5
            box = CGRect(x: f.midX - s / CGFloat(w) / 2, y: (1 - f.midY) - s / CGFloat(h) / 2, width: s / CGFloat(w), height: s / CGFloat(h))
        } else {
            var (x0, x1, y0, y1) = (64, -1, 64, -1)
            for k in 0..<small.count where small[k] >= 128 {
                x0 = min(x0, k % 64); x1 = max(x1, k % 64); y0 = min(y0, k / 64); y1 = max(y1, k / 64)
            }
            guard x1 >= x0 else { out.append([0, 0, 0, 0]); continue }
            let bw = CGFloat(x1 - x0 + 1) / 64 * CGFloat(w), bh = CGFloat(y1 - y0 + 1) / 64 * CGFloat(h)
            let s = min(bw, bh * 0.45)
            let cx = (CGFloat(x0) + CGFloat(x1 - x0 + 1) / 2) / 64
            box = CGRect(x: cx - s / CGFloat(w) / 2, y: CGFloat(y0) / 64, width: s / CGFloat(w), height: s / CGFloat(h))
        }
        let q = { (v: CGFloat) -> UInt8 in UInt8(max(0, min(255, (v * 255).rounded()))) }
        box = box.intersection(CGRect(x: 0, y: 0, width: 1, height: 1))
        out.append([q(box.minX), q(box.minY), q(box.width), q(box.height)])
    }
    return out
}

/// The joints the engine reads from a body pose, in the order of its table (`classic_people.rs` `JOINTS`).
let poseJoints: [VNHumanBodyPoseObservation.JointName] = [
    .nose, .leftEye, .rightEye, .leftEar, .rightEar, .neck, .leftShoulder, .rightShoulder, .leftElbow, .rightElbow,
    .leftWrist, .rightWrist, .root, .leftHip, .rightHip, .leftKnee, .rightKnee, .leftAnkle, .rightAnkle,
]

/// Little-endian writing for the `people` report.
struct Report {
    var b: [UInt8] = []
    mutating func u32(_ v: Int) { withUnsafeBytes(of: UInt32(truncatingIfNeeded: max(0, v)).littleEndian) { b += $0 } }
    mutating func f32(_ v: CGFloat) { withUnsafeBytes(of: Float(v).bitPattern.littleEndian) { b += $0 } }
}

/// Everything the engine needs to tell the people of the photo apart (`crates/engine/src/classic_people.rs`), in one
/// run: the faces (with the chin and which way is down from the landmarks), the body poses, Vision's person instances
/// and person segmentation of the whole frame, and for each face the person instance under it in a crop around them.
/// (Over the whole frame Vision gives at most four instances and misses people in a big group; a crop around one
/// face finds them, and a skeleton the whole frame missed. Crops still merge people who touch: the engine splits
/// those.) `nil`: no faces and no people.
func peopleReport() throws -> [UInt8]? {
    let rects = VNDetectFaceRectanglesRequest()
    try handler.perform([rects])
    var faces = rects.results ?? []
    // (no face in a dark frame: the faces, their landmarks and their crops from its lifted copy; the whole frame's
    // instances, segmentation and poses still from the picture as it is)
    var (faceHandler, faceCG): (VNImageRequestHandler, CGImage) = (handler, cg)
    if faces.isEmpty, let up = lifted(rgb), let c = image(up) {
        let hh = VNImageRequestHandler(cgImage: c, options: [:])
        let again = VNDetectFaceRectanglesRequest()
        if (try? hh.perform([again])) != nil, let found = again.results, !found.isEmpty { (faces, faceHandler, faceCG) = (found, hh, c) }
    }
    var marks: [VNFaceObservation] = []
    if !faces.isEmpty {
        let lm = VNDetectFaceLandmarksRequest()
        lm.inputFaceObservations = faces
        if (try? faceHandler.perform([lm])) != nil { marks = lm.results ?? [] }
    }
    let pose = VNDetectHumanBodyPoseRequest()
    let poses: [VNHumanBodyPoseObservation] = (try? handler.perform([pose])) != nil ? (pose.results ?? []) : []
    let inst = VNGeneratePersonInstanceMaskRequest()
    try handler.perform([inst])
    var whole: [(Double, [UInt8])] = []
    if let o = inst.results?.first {
        for i in o.allInstances {
            let m = CIImage(cvPixelBuffer: try o.generateScaledMaskForImage(forInstances: IndexSet(integer: i), from: handler))
            let small = bytes(m, 64, 64)
            var (sum, sx) = (0.0, 0.0)
            for k in 0..<small.count where small[k] >= 128 { sum += 1; sx += Double(k % 64) }
            // (a speck is not a person)
            if sum >= 6 { whole.append((sx / sum, bytes(m, side, side))) }
        }
    }
    whole.sort { $0.0 < $1.0 }
    guard !faces.isEmpty || !whole.isEmpty else { return nil }
    let segImage: CIImage? = (try? personMask()) ?? nil
    let segMask = segImage.map { bytes($0, side, side) } ?? [UInt8](repeating: 0, count: side * side)

    let (W, H) = (CGFloat(w), CGFloat(h))
    // faces in pixels, top-left origin
    let px = faces.map { f -> CGRect in
        let r = VNImageRectForNormalizedRect(f.boundingBox, w, h)
        return CGRect(x: r.minX, y: H - r.maxY, width: r.width, height: r.height)
    }
    // crops only for the faces that can be people (the engine drops faces under 0.3 of the widest), the largest 24
    let widest = px.map(\.width).max() ?? 0
    let cropped = Set(px.indices.filter { px[$0].width >= widest * 0.3 }.sorted { px[$0].width > px[$1].width }.prefix(24))

    // skeletons as joints in the frame (0..1, top-left origin): the whole frame's, then any a face's crop finds for a
    // face no skeleton of the whole frame has its head in (in the dark the whole frame now and then finds none)
    typealias Joint = (Int, CGFloat, CGFloat, CGFloat)
    func joints(_ o: VNHumanBodyPoseObservation, in box: CGRect) -> [Joint] {
        let pts = (try? o.recognizedPoints(.all)) ?? [:]
        return poseJoints.enumerated().compactMap { (i, j) -> Joint? in
            guard let p = pts[j], p.confidence > 0.1 else { return nil }
            return (i, (box.minX + p.location.x * box.width) / W, (box.minY + (1 - p.location.y) * box.height) / H, CGFloat(p.confidence))
        }
    }
    var skeletons = poses.map { joints($0, in: CGRect(x: 0, y: 0, width: W, height: H)) }
    let headIn = { (s: [Joint], p: CGRect) -> Bool in
        let g = p.insetBy(dx: -p.width * 0.2, dy: -p.height * 0.2)
        return s.filter { $0.0 <= 2 && $0.3 >= 0.3 && g.contains(CGPoint(x: $0.1 * W, y: $0.2 * H)) }.count >= 2
    }

    var r = Report()
    for (k, f) in faces.enumerated() {
        let p = px[k]
        r.f32(p.minX / W); r.f32(p.minY / H); r.f32(p.width / W); r.f32(p.height / H)
        r.f32(CGFloat(f.confidence))
        // the chin (the middle of the face contour) and which way is down from it (from the ear-to-ear line to the chin)
        let m = marks.min { a, b in
            hypot(a.boundingBox.midX - f.boundingBox.midX, a.boundingBox.midY - f.boundingBox.midY)
                < hypot(b.boundingBox.midX - f.boundingBox.midX, b.boundingBox.midY - f.boundingBox.midY)
        }
        var chin: (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 0)
        if let m, hypot(m.boundingBox.midX - f.boundingBox.midX, m.boundingBox.midY - f.boundingBox.midY) < f.boundingBox.width * 0.3,
           let c = m.landmarks?.faceContour?.pointsInImage(imageSize: CGSize(width: w, height: h)), c.count >= 5 {
            let pts = c.map { CGPoint(x: $0.x, y: H - $0.y) }
            let (a, b, ch) = (pts[0], pts[pts.count - 1], pts[pts.count / 2])
            let (dx, dy) = (ch.x - (a.x + b.x) / 2, ch.y - (a.y + b.y) / 2)
            let n = hypot(dx, dy)
            if n > 1e-3 { chin = (ch.x / W, ch.y / H, dx / n, dy / n) }
        }
        r.f32(chin.0); r.f32(chin.1); r.f32(chin.2); r.f32(chin.3)
        r.f32(CGFloat(f.roll?.doubleValue ?? 0))
        // the crop: 2.6 face widths each side, from 0.8 face heights above the face to 7.2 below it
        var crop = CGRect(x: p.midX - p.width * 2.6, y: p.minY - p.height * 0.8, width: p.width * 5.2, height: p.height * 8)
        crop = crop.intersection(CGRect(x: 0, y: 0, width: W, height: H)).integral
        var (label, holds) = (0, 0)
        var mask: (Int, Int, [UInt8]) = (0, 0, [])
        if cropped.contains(k), crop.width >= 8, crop.height >= 8, let c = faceCG.cropping(to: crop) {
            let ch = VNImageRequestHandler(cgImage: c, options: [:])
            // (the crop, then a tighter one round the head and shoulders)
            let tight = CGRect(x: p.midX - p.width * 1.6, y: p.minY - p.height * 0.6, width: p.width * 3.2, height: p.height * 4.6)
                .intersection(CGRect(x: 0, y: 0, width: W, height: H)).integral
            for (box, img) in [(crop, c), (tight, tight.width >= 8 && tight.height >= 8 ? faceCG.cropping(to: tight) : nil)] {
                guard let img, !skeletons.contains(where: { headIn($0, p) }) else { continue }
                let pr = VNDetectHumanBodyPoseRequest()
                if (try? VNImageRequestHandler(cgImage: img, options: [:]).perform([pr])) != nil,
                   let s = (pr.results ?? []).map({ joints($0, in: box) }).first(where: { headIn($0, p) }) {
                    skeletons.append(s)
                }
            }
            let ir = VNGeneratePersonInstanceMaskRequest()
            if (try? ch.perform([ir])) != nil, let o = ir.results?.first {
                let lm = o.instanceMask
                CVPixelBufferLockBaseAddress(lm, .readOnly)
                let (mw, mh, rb) = (CVPixelBufferGetWidth(lm), CVPixelBufferGetHeight(lm), CVPixelBufferGetBytesPerRow(lm))
                let base = CVPixelBufferGetBaseAddress(lm)!.assumingMemoryBound(to: UInt8.self)
                // the label at a frame pixel (top-left origin), 0 outside the crop
                let at = { (x: CGFloat, y: CGFloat) -> Int in
                    let (u, v) = ((x - crop.minX) / crop.width, (y - crop.minY) / crop.height)
                    guard u >= 0, u < 1, v >= 0, v < 1 else { return 0 }
                    return Int(base[min(mh - 1, Int(v * CGFloat(mh))) * rb + min(mw - 1, Int(u * CGFloat(mw)))])
                }
                label = at(p.midX, p.midY)
                if label == 0 {
                    // a face whose centre misses its outline (a turned head, hair over it): the commonest person in
                    // the lower half of the face and a band under it, when there is enough of them
                    var count = [Int](repeating: 0, count: 256)
                    var area = 0
                    var y = p.midY
                    while y < p.maxY + p.height * 0.5 {
                        var x = p.minX
                        while x < p.maxX { count[at(x, y)] += 1; area += 1; x += max(1, p.width / 24) }
                        y += max(1, p.height / 24)
                    }
                    if let best = (1..<256).max(by: { count[$0] < count[$1] }), count[best] * 100 >= area * 15 { label = best }
                }
                if label > 0 { holds = px.filter { at($0.midX, $0.midY) == label }.count }
                CVPixelBufferUnlockBaseAddress(lm, .readOnly)
                if label > 0, let m = try? o.generateScaledMaskForImage(forInstances: IndexSet(integer: label), from: ch) {
                    let s = min(1, 768 / max(crop.width, crop.height))
                    let (ow, oh) = (max(1, Int((crop.width * s).rounded())), max(1, Int((crop.height * s).rounded())))
                    mask = (ow, oh, bytes(CIImage(cvPixelBuffer: m), ow, oh))
                } else {
                    label = 0
                }
            }
        }
        r.u32(label); r.u32(holds)
        r.f32(crop.minX / W); r.f32(crop.minY / H); r.f32(crop.maxX / W); r.f32(crop.maxY / H)
        r.u32(mask.0); r.u32(mask.1); r.b += mask.2
    }
    for s in skeletons {
        r.u32(s.count)
        for (i, x, y, c) in s {
            r.b.append(UInt8(i))
            r.f32(x); r.f32(y); r.f32(c)
        }
    }
    for (_, m) in whole { r.b += m }
    r.b += segMask
    var head = Report()
    head.b += Array("LCPP".utf8)
    head.u32(1); head.u32(faces.count); head.u32(skeletons.count); head.u32(whole.count); head.u32(side)
    return head.b + r.b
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

/// The writing in the photo (signs, labels, lettering on clothes): the letters themselves, not the boxes around them.
/// Vision finds each line of text; inside it the letters are the pixels on the other side of the line's own
/// light/dark split from its surround.
func textMask() throws -> [UInt8]? {
    let req = VNRecognizeTextRequest()
    req.recognitionLevel = .accurate
    req.usesLanguageCorrection = false
    try handler.perform([req])
    let lines = req.results ?? []
    guard !lines.isEmpty else { return nil }
    var cov = [UInt8](repeating: 0, count: w * h)
    let (fw, fh) = (CGFloat(w), CGFloat(h))
    for o in lines {
        let q = [o.topLeft, o.topRight, o.bottomRight, o.bottomLeft].map { CGPoint(x: $0.x * fw, y: $0.y * fh) }
        let c = centre(q)
        let tall = hypot(q[0].x - q[3].x, q[0].y - q[3].y)
        let grow = { (k: CGFloat) -> [CGPoint] in
            q.map { p in
                let (dx, dy) = (p.x - c.x, p.y - c.y)
                let d = max(1, hypot(dx, dy))
                return CGPoint(x: p.x + dx / d * tall * k, y: p.y + dy / d * tall * k)
            }
        }
        let one = Canvas()
        one.fill(grow(0.45), 0.5)
        one.fill(grow(0.12), 1)
        let m = one.data
        var (x0, x1, y0, y1) = (w, -1, h, -1)
        for p in grow(0.45) {
            x0 = min(x0, Int(p.x.rounded(.down))); x1 = max(x1, Int(p.x.rounded(.up)))
            y0 = min(y0, h - 1 - Int(p.y.rounded(.up))); y1 = max(y1, h - 1 - Int(p.y.rounded(.down)))
        }
        (x0, y0, x1, y1) = (max(0, x0), max(0, y0), min(w - 1, x1), min(h - 1, y1))
        guard x1 > x0, y1 > y0 else { continue }
        // Otsu's split of the line's luminance
        var hist = [Int](repeating: 0, count: 256)
        var inner: [Int] = []
        for y in y0...y1 { for x in x0...x1 where m[y * w + x] > 200 { let i = y * w + x; inner.append(i); hist[Int(lum(i))] += 1 } }
        guard inner.count > 16 else { continue }
        let total = Double(inner.count)
        var sumAll = 0.0
        for v in 0..<256 { sumAll += Double(v * hist[v]) }
        var (wb, sumB, best, cut) = (0.0, 0.0, -1.0, 128)
        for v in 0..<256 {
            wb += Double(hist[v]); if wb == 0 { continue }
            let wf = total - wb; if wf == 0 { break }
            sumB += Double(v * hist[v])
            let between = wb * wf * pow(sumB / wb - (sumAll - sumB) / wf, 2)
            if between > best { best = between; cut = v }
        }
        // the surround's side of the split: what the ring around the line mostly is (else the commoner side)
        var (ringDark, ringLight, dark) = (0, 0, 0)
        for y in y0...y1 { for x in x0...x1 { let i = y * w + x; if m[i] > 60 && m[i] <= 200 { if Int(lum(i)) <= cut { ringDark += 1 } else { ringLight += 1 } } } }
        for i in inner where Int(lum(i)) <= cut { dark += 1 }
        let surroundDark = ringDark + ringLight > 32 ? ringDark >= ringLight : dark * 2 >= inner.count
        for i in inner where (Int(lum(i)) <= cut) != surroundDark { cov[i] = 255 }
    }
    return cov.contains(255) ? cov : nil
}

/// The `body` mode's other planes, filled by `faceFeature` (photo-sized, 255 = in; set for each request by `begin`).
var bodyFace: [UInt8] = []
var bodyHair: [UInt8] = []

/// A photo-sized plane with a pixel of feather, stretched to `side` x `side` (the small parts keep smooth edges).
func feathered(_ cov: [UInt8]) -> [UInt8]? {
    guard let p = CGDataProvider(data: Data(cov) as CFData),
          let g = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(),
                          bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue), provider: p, decode: nil, shouldInterpolate: true,
                          intent: .defaultIntent) else { return nil }
    let soft = CIImage(cgImage: g).clampedToExtent().applyingGaussianBlur(sigma: Double(max(w, h)) / 700).cropped(to: CGRect(x: 0, y: 0, width: w, height: h))
    return bytes(soft, side, side)
}

func faceFeature() throws -> [UInt8]? {
    let req = VNDetectFaceLandmarksRequest()
    try handler.perform([req])
    var faces = (req.results ?? []).filter { $0.landmarks != nil }
    if faces.isEmpty, liftForFaces() {
        let again = VNDetectFaceLandmarksRequest()
        try handler.perform([again])
        faces = (again.results ?? []).filter { $0.landmarks != nil }
    }
    guard !faces.isEmpty else { return nil }
    let size = CGSize(width: w, height: h)
    let canvas = Canvas()
    // body: face skin into `cov`, hair into `bodyHair`, the face outlines into `bodyFace`
    let body = mode == "body"
    let needPerson = mode == "faceskin" || mode == "hair" || body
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
            guard il.count >= 3, ol.count >= 3 else { continue }
            // Vision's inner-lip outline is a coarse box in the middle of the mouth: it finds the mouth, not the
            // teeth. The teeth are grown from it by colour: inside the whole mouth (the outer lip line, a little
            // wider), every pixel that is as little red as the teeth it starts on and not much darker, and that
            // touches them. So the row runs out to the corners of a smile and stops at the lips and gums.
            let red = { (i: Int) -> Double in
                let (r, g, b) = (Double(rgb[i * 3]), Double(rgb[i * 3 + 1]), Double(rgb[i * 3 + 2]))
                return (r - (g + b) / 2) / (r + g + b + 1)
            }
            let lipsC = Canvas(); lipsC.fill(ol); lipsC.fill(il, 0)
            let ld = lipsC.data
            var ll: [Double] = [], ls: [Double] = [], lr: [Double] = []
            for i in 0..<(w * h) where ld[i] > 127 { ll.append(lum(i)); ls.append(sat(i)); lr.append(red(i)) }
            let (ml, ms, mr) = (median(ll), median(ls), median(lr))
            one.fill(il)
            let d = one.data
            // what the teeth look like here: the bright, pale pixels between the lips
            var tl: [Double] = [], tr: [Double] = []
            var seeds: [Int] = []
            for i in 0..<(w * h) where d[i] > 127 && lum(i) > ml * 1.08 && sat(i) < max(ms * 0.8, 0.12) {
                tl.append(lum(i)); tr.append(red(i)); seeds.append(i)
            }
            guard !seeds.isEmpty else { continue }
            let (toothL, toothR) = (median(tl), median(tr))
            let mouthW = width(ol)
            let mouth = Canvas(); mouth.fill(ol); mouth.stroke(ol, mouthW * 0.06, 1)
            let md = mouth.data
            let maxRed = toothR + max((mr - toothR) * 0.45, 0.012)
            let minLum = min(toothL * 0.55, ml * 1.02)
            let tooth = { (i: Int) -> Bool in md[i] > 127 && red(i) < maxRed && lum(i) > minLum }
            var seen = [Bool](repeating: false, count: w * h)
            var stack = seeds.filter(tooth)
            for i in stack { seen[i] = true }
            while let i = stack.popLast() {
                cov[i] = 255
                let (x, y) = (i % w, i / w)
                for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] where nx >= 0 && nx < w && ny >= 0 && ny < h {
                    let n = ny * w + nx
                    if !seen[n] && tooth(n) { seen[n] = true; stack.append(n) }
                }
            }
            continue
        case "faceskin", "hair", "body":
            let outline = faceOutline(jaw, lb + rb)
            guard !outline.isEmpty else { continue }
            if body {
                // the whole face (its parts too), a little past the drawn outline so the face's rim is not body skin
                let fa = Canvas(); fa.fill(outline); fa.stroke(outline, width(outline) * 0.06, 1)
                let fd = fa.data
                for i in 0..<(w * h) where fd[i] > bodyFace[i] { bodyFace[i] = fd[i] }
            }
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
            // how like the skin's colour a pixel is; `shade`: allowing for shadow (the darker the pixel, the noisier its
            // colour: a shaded cheek drifts further from the lit one's)
            let skinTo = { (i: Int, shade: Bool) -> Double in
                let s = Double(rgb[i * 3]) + Double(rgb[i * 3 + 1]) + Double(rgb[i * 3 + 2]) + 1
                let dc = hypot(Double(rgb[i * 3]) / s - mr, Double(rgb[i * 3 + 1]) / s - mg)
                let tol = shade ? 0.035 + 1.5 / s : 0.035
                return 1 - min(max((dc - tol) / tol, 0), 1)
            }
            let skinLike = { (i: Int) -> Double in skinTo(i, false) }
            if mode == "faceskin" || body {
                // the middle of the outline (farther than 8 % of the face's width from its edge) and below the brows is
                // face whatever its light: the colour and brightness tests only decide the rim and the forehead, where
                // hair, a collar or the background can be inside the drawn outline
                let faceW = width(outline)
                let rim = Canvas(); rim.fill(outline); rim.stroke(outline, faceW * 0.16, 0)
                let brow = Canvas()
                if !lb.isEmpty, !rb.isEmpty, jaw.count >= 3 {
                    let (lc, rc, chin) = (centre(lb), centre(rb), jaw[jaw.count / 2])
                    let len = max(hypot(rc.x - lc.x, rc.y - lc.y), 1)
                    let u = CGPoint(x: (rc.x - lc.x) / len, y: (rc.y - lc.y) / len)
                    // (the side of the brow line away from the chin)
                    let toChin = (chin.x - lc.x) * -u.y + (chin.y - lc.y) * u.x
                    let n = toChin > 0 ? CGPoint(x: u.y, y: -u.x) : CGPoint(x: -u.y, y: u.x)
                    let far = faceW * 4
                    let a = CGPoint(x: lc.x - u.x * far, y: lc.y - u.y * far), b = CGPoint(x: rc.x + u.x * far, y: rc.y + u.y * far)
                    let above = [a, b, CGPoint(x: b.x + n.x * far, y: b.y + n.y * far), CGPoint(x: a.x + n.x * far, y: a.y + n.y * far)]
                    rim.fill(above, 0)
                    brow.fill(above)
                }
                let core = rim.data
                let forehead = brow.data
                let inner = Canvas(); inner.fill(outline); inner.stroke(outline, faceW * 0.16, 0)
                let middle = inner.data
                // hair is about as dark and as colourful as the eyebrows: on the forehead, what is clearly brighter
                // than them is skin even where its colour is off (a sunlit or blown patch)
                let browC = Canvas(); browC.fill(lb); browC.fill(rb); let bd = browC.data
                var bl: [Double] = [], bs: [Double] = []
                for i in 0..<(w * h) where bd[i] > 127 { bl.append(lum(i)); bs.append(sat(i)) }
                let (browL, browS) = (median(bl), median(bs))
                let hairLike = { (i: Int) -> Bool in !bl.isEmpty && lum(i) < browL * 1.6 + 25 && sat(i) < browS + 0.22 }
                for i in 0..<(w * h) where sd[i] > 0 {
                    let p = Double(person?[i] ?? 255) / 255
                    // under the brows only the near-black (under about a twelfth of the lit skin) is too dark to be
                    // skin; on the forehead, where hair is, the old strict tests (under about a third)
                    let low = forehead[i] > 127
                    let dark = cr.isEmpty ? 1.0 : low ? min(max((lum(i) - mlum * 0.3) / (mlum * 0.25 + 1), 0), 1)
                        : min(max((lum(i) - mlum * 0.08) / (mlum * 0.12 + 1), 0), 1)
                    let gated = p * (cr.isEmpty ? 1 : skinTo(i, !low)) * dark
                    let sure = core[i] > 127 || (middle[i] > 127 && !hairLike(i))
                    let v = Double(sd[i]) * (sure ? max(gated, 0.85 * p) : gated)
                    cov[i] = max(cov[i], UInt8(v.rounded()))
                }
            }
            if mode == "hair" || body {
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
                        if body { bodyHair[i] = max(bodyHair[i], UInt8(min(v, 255).rounded())) } else { cov[i] = max(cov[i], UInt8(min(v, 255).rounded())) }
                    }
                }
            }
            continue
        default: fail("lcc-vision: unknown mode \(mode)", 64)
        }
        let d = one.data
        for i in 0..<(w * h) { cov[i] = max(cov[i], d[i]) }
    }
    _ = canvas
    return cov
}

/// The depth map of the photo, nearest = 255, from the Core ML model the environment names.
func depthMap() throws -> [UInt8] {
    guard let path = depthModelPath, FileManager.default.fileExists(atPath: path) else {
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

/// Takes the request `args` (the command line's: `lcc-vision mode in.rgb width height out.gray side`) and reads its
/// picture; fails on a bad one.
func begin(_ args: [String]) {
    a = args
    w = a.count == 7 ? (Int(a[3]) ?? 0) : 0
    h = a.count == 7 ? (Int(a[4]) ?? 0) : 0
    side = a.count == 7 ? (Int(a[6]) ?? 0) : 0
    guard a.count == 7, w > 0, h > 0, side > 0, side <= 2048 else {
        fail("usage: lcc-vision <mode> <in.rgb> <width> <height> <out.gray> <side>", 64)
    }
    mode = a[1]
    guard let rgbData = FileManager.default.contents(atPath: a[2]), rgbData.count == w * h * 3 else { fail("lcc-vision: bad input", 66) }
    rgb = [UInt8](rgbData)
    guard let given = image(rgb) else { fail("lcc-vision: bad image", 66) }
    cg = given
    handler = VNImageRequestHandler(cgImage: cg, options: [:])
    personMade = nil
    bodyFace = [UInt8](repeating: 0, count: mode == "body" ? w * h : 0)
    bodyHair = [UInt8](repeating: 0, count: mode == "body" ? w * h : 0)
}

/// The answer to the request `begin` took: 0 when the selection is written, 2 when there is nothing to select (fails on
/// an error).
func answer() -> Int32 {
    var out: [UInt8]
    do {
        switch mode {
        case "warm":
            // (serve: Vision's models loaded ahead of the first selection, on any small picture; nothing is written)
            let seg = VNGeneratePersonSegmentationRequest()
            seg.qualityLevel = .accurate
            seg.outputPixelFormat = kCVPixelFormatType_OneComponent8
            for r in [VNGenerateForegroundInstanceMaskRequest(), seg, VNGeneratePersonInstanceMaskRequest(), VNDetectFaceRectanglesRequest(),
                      VNDetectFaceLandmarksRequest(), VNDetectHumanBodyPoseRequest()] as [VNRequest] {
                _ = try? handler.perform([r])
            }
            return 2
        case "depth":
            out = try depthMap()
        case "people":
            // the `people` report (a binary layout of its own, not a coverage grid)
            guard let report = try peopleReport() else { return 2 }
            do { try Data(report).write(to: URL(fileURLWithPath: a[5])) } catch { fail("lcc-vision: \(error.localizedDescription)", 73) }
            return 0
        case "persons":
            // every person, one after the other: `side` x `side` bytes each, then four bytes each for their face
            let people = try personInstances()
            guard !people.isEmpty else { return 2 }
            out = []
            for m in people { out += bytes(m, side, side) }
            for b in try faceBoxes(people) { out += b }
        case "person":
            guard let m = try personMask() else { return 2 }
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
                guard let m = try personMask() else { return 2 }
                out = bytes(m, side, side)
            }
        case "body":
            // the face parts (none when Vision finds no face: Body Skin and Clothes still have the person), then the person
            let skin = try faceFeature() ?? [UInt8](repeating: 0, count: w * h)
            let person = try personMask().map { bytes($0, side, side) } ?? [UInt8](repeating: 0, count: side * side)
            guard skin.contains(where: { $0 >= 64 }) || person.contains(where: { $0 >= 64 }) else { return 2 }
            guard let s = feathered(skin), let f = feathered(bodyFace), let hr = feathered(bodyHair) else { return 2 }
            do { try Data(s + f + hr + person).write(to: URL(fileURLWithPath: a[5])) } catch { fail("lcc-vision: \(error.localizedDescription)", 73) }
            return 0
        default:
            guard let cov = try (mode == "text" ? textMask() : faceFeature()) else { return 2 }
            // a pixel of feather, so small parts keep smooth edges on the stored grid
            guard let soft = feathered(cov) else { return 2 }
            out = soft
        }
        // LCC_PERSON=n: only person n of the photo (1 = the leftmost): themselves, or that part of them
        if let n = ProcessInfo.processInfo.environment["LCC_PERSON"].flatMap({ Int($0) }), mode != "persons", mode != "people", mode != "depth", mode != "subject", mode != "text" {
            let people = try personInstances()
            guard n >= 1, n <= people.count else { return 2 }
            let own = bytes(people[n - 1], side, side)
            if mode == "person" {
                out = own
            } else {
                for i in 0..<out.count { out[i] = UInt8(Int(out[i]) * min(255, Int(own[i]) * 2) / 255) }
            }
        }
    } catch { fail("lcc-vision: \(error.localizedDescription)", 70) }
    // (a weak selection, a face deep in shadow, is still one: the engine keeps anything at a quarter and up)
    guard out.contains(where: { $0 >= 64 }) else { return 2 }
    do { try Data(out).write(to: URL(fileURLWithPath: a[5])) } catch { fail("lcc-vision: \(error.localizedDescription)", 73) }
    return 0
}

if serving {
    print("lcc-vision serve 1")
    fflush(stdout)
    while let line = readLine() {
        let f = line.components(separatedBy: "\t")
        depthModelPath = f.count > 6 && !f[6].isEmpty ? f[6] : nil
        let code: Int32 = autoreleasepool {
            begin(["lcc-vision"] + Array(f.prefix(6)))
            return answer()
        }
        print(code)
        fflush(stdout)
    }
    exit(0)
}
begin(CommandLine.arguments)
exit(answer())
