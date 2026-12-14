// LightCraft Classic: the Remove tool's fill models on Core ML (the LaMa eraser today; later packs use the same
// protocol), as a long-lived helper the engine starts on first use (crates/engine/src/classic_remove_helper.rs).
// It runs on this Mac: nothing is sent anywhere.
//
// usage:
//   lcc-remove --serve --cache <dir> [--idle-minutes N]   speak the protocol below on stdin/stdout
//   lcc-remove --describe <model> --cache <dir> [--units all|cpu|gpu|ane]
//                                                          load a model and print what was found in it
//   lcc-remove --selftest                                  check the codec and the test engine (needs no model)
//
// Protocol, version 1. Integers are little-endian. Every message is a frame: a u32 body length (1 to 64 MiB),
// then the body, whose first byte is the message's tag.
//   requests (engine -> helper)
//     0x01 Load     u8 compute units (0 all, 1 CPU only, 2 CPU and GPU, 3 CPU and Neural Engine), u32 n,
//                   n bytes of UTF-8 path: a .mlpackage or .mlmodel (compiled into the cache once and reused while
//                   it is newer than the source) or a compiled .mlmodelc; "builtin:echo" is the test engine
//                   ("builtin:slow-echo": the same, a second per seed)
//     0x02 Run      u64 job, u32 w, u32 h, u8 sample format (0 u8, 1 f16), u32 k, k x u64 seed,
//                   w*h*3 samples of RGB in 0...1 (interleaved, top row first), then w*h bytes of hole (non-zero:
//                   fill this pixel)
//     0x03 Cancel   u64 job
//     0x04 Quit
//   events (helper -> engine)
//     0x80 Hello    u32 protocol version, once at start
//     0x81 Ready    u32 w, u32 h (the input size the model takes; 0 = any), u32 n, n bytes of UTF-8 description of
//                   the model's inputs and outputs and which ones the helper uses
//     0x82 Progress u64 job, u32 done, u32 total
//     0x83 Result   u64 job, u32 index (of the seed), u32 w, u32 h, u8 sample format, w*h*3 samples of RGB
//     0x84 Error    u64 job (0: not about a job, e.g. a Load), u32 n, n bytes of UTF-8 text
//     0x85 Done     u64 job, u8 cancelled
// A Run gets one Result per seed (in the request's sample format), then Done; or an Error, which ends the job.
// Cancel is honoured between seeds: one prediction can't be interrupted, so the engine kills the helper when it
// must stop at once. The helper exits on Quit, at the end of stdin, or after N idle minutes (default 5, 0 never).
//
// The models' input and output names aren't known in advance (a converted model names them as its converter
// pleased), so they are found from the model's description at load: the picture is the input with three channels
// (an image or a multi-array), the hole the one with one channel, the result the output with three channels.
// Multi-array pictures are given as 0...1 and the hole as 0/1; an output above 1.5 anywhere is read as 0...255.
import Foundation
import CoreML
import CoreImage
import CoreGraphics
import CoreVideo

let protocolVersion: UInt32 = 1
let maxFrame = 64 << 20
/// The largest side a Run may have, so a corrupt header can't ask for a huge buffer.
let maxSide = 8192

func log(_ s: String) { FileHandle.standardError.write(("lcc-remove: " + s + "\n").data(using: .utf8) ?? Data()) }

// MARK: - half floats (written out: Float16 doesn't exist on Intel Macs)

func halfToFloat(_ h: UInt16) -> Float {
    let sign: Float = (h & 0x8000) != 0 ? -1 : 1
    let e = Int((h >> 10) & 0x1f), m = Float(h & 0x3ff)
    if e == 0 { return sign * m * 0x1p-24 }
    if e == 31 { return m == 0 ? sign * .infinity : .nan }
    return sign * (1 + m / 1024) * Float(sign: .plus, exponent: e - 15, significand: 1)
}

/// Rounds to the nearest half, ties to even.
func floatToHalf(_ f: Float) -> UInt16 {
    let bits = f.bitPattern
    let sign = UInt16((bits >> 16) & 0x8000)
    if f.isNaN { return 0x7e00 }
    let a = abs(f)
    if a >= 65520 { return sign | 0x7c00 }
    if a < 0x1p-14 { return sign | UInt16((a * 0x1p24).rounded(.toNearestOrEven)) }
    var e = Int((bits >> 23) & 0xff) - 127 + 15
    var m = (bits & 0x7f_ffff) >> 13
    let rest = bits & 0x1fff
    if rest > 0x1000 || (rest == 0x1000 && (m & 1) == 1) {
        m += 1
        if m == 0x400 { m = 0; e += 1 }
    }
    if e >= 31 { return sign | 0x7c00 }
    return sign | UInt16(e) << 10 | UInt16(m)
}

// MARK: - codec

enum CodecError: Error, CustomStringConvertible {
    case truncated, oversize(Int), empty, unknownTag(UInt8), malformed(String)
    var description: String {
        switch self {
        case .truncated: return "the message ends early"
        case .oversize(let n): return "a frame of \(n) bytes is over the \(maxFrame)-byte limit"
        case .empty: return "an empty frame"
        case .unknownTag(let t): return "unknown message 0x\(String(t, radix: 16))"
        case .malformed(let s): return s
        }
    }
}

struct ByteReader {
    let b: [UInt8]
    var at = 0
    init(_ b: [UInt8]) { self.b = b }
    var rest: Int { b.count - at }
    mutating func take(_ n: Int) throws -> ArraySlice<UInt8> {
        guard n >= 0, rest >= n else { throw CodecError.truncated }
        defer { at += n }
        return b[at..<(at + n)]
    }
    mutating func u8() throws -> UInt8 { try take(1).reduce(0) { _, x in x } }
    mutating func u32() throws -> UInt32 {
        var v: UInt32 = 0
        for (k, x) in try take(4).enumerated() { v |= UInt32(x) << (8 * UInt32(k)) }
        return v
    }
    mutating func u64() throws -> UInt64 {
        var v: UInt64 = 0
        for (k, x) in try take(8).enumerated() { v |= UInt64(x) << (8 * UInt64(k)) }
        return v
    }
    mutating func text() throws -> String {
        let n = Int(try u32())
        guard let s = String(bytes: try take(n), encoding: .utf8) else { throw CodecError.malformed("text that isn't UTF-8") }
        return s
    }
    /// `count` samples in format `f` (0 u8, 1 f16) as 0...1 floats.
    mutating func samples(_ count: Int, _ f: UInt8) throws -> [Float] {
        if f == 0 { return try take(count).map { Float($0) / 255 } }
        let raw = try take(count * 2)
        var out = [Float](repeating: 0, count: count)
        var i = raw.startIndex
        for k in 0..<count {
            out[k] = halfToFloat(UInt16(raw[i]) | UInt16(raw[i + 1]) << 8)
            i += 2
        }
        return out
    }
}

struct ByteWriter {
    var b: [UInt8] = []
    mutating func u8(_ v: UInt8) { b.append(v) }
    mutating func u32(_ v: UInt32) { for k in 0..<4 { b.append(UInt8(truncatingIfNeeded: v >> (8 * UInt32(k)))) } }
    mutating func u64(_ v: UInt64) { for k in 0..<8 { b.append(UInt8(truncatingIfNeeded: v >> (8 * UInt64(k)))) } }
    mutating func text(_ s: String) { let u = Array(s.utf8); u32(UInt32(u.count)); b += u }
    mutating func samples(_ v: [Float], _ f: UInt8) {
        b.reserveCapacity(b.count + v.count * (f == 0 ? 1 : 2))
        for x in v {
            let c = x.isNaN ? 0 : min(max(x, 0), 1)
            if f == 0 {
                b.append(UInt8((c * 255).rounded()))
            } else {
                let h = floatToHalf(c)
                b.append(UInt8(h & 0xff)); b.append(UInt8(h >> 8))
            }
        }
    }
}

struct RunJob: Equatable {
    var id: UInt64
    var w: Int
    var h: Int
    var format: UInt8
    var seeds: [UInt64]
    var rgb: [Float]
    var hole: [UInt8]
}

enum Request {
    case load(path: String, units: UInt8)
    case run(RunJob)
    case cancel(UInt64)
    case quit
}

enum Event {
    case hello(UInt32)
    case ready(w: Int, h: Int, description: String)
    case progress(job: UInt64, done: Int, total: Int)
    case result(job: UInt64, index: Int, w: Int, h: Int, format: UInt8, rgb: [Float])
    case error(job: UInt64, text: String)
    case done(job: UInt64, cancelled: Bool)
}

func frame(_ body: [UInt8]) -> [UInt8] {
    var w = ByteWriter()
    w.u32(UInt32(body.count))
    return w.b + body
}

/// The first frame in `bytes`: its body and the bytes it took, `nil` when `bytes` is empty.
func unframe(_ bytes: [UInt8]) throws -> ([UInt8], Int)? {
    if bytes.isEmpty { return nil }
    var r = ByteReader(bytes)
    let n = Int(try r.u32())
    guard n > 0 else { throw CodecError.empty }
    guard n <= maxFrame else { throw CodecError.oversize(n) }
    return (Array(try r.take(n)), 4 + n)
}

func bytesPerSample(_ f: UInt8) -> Int { f == 0 ? 1 : 2 }

func decodeRequest(_ body: [UInt8]) throws -> Request {
    var r = ByteReader(body)
    let tag = try r.u8()
    switch tag {
    case 0x01:
        let units = try r.u8()
        return .load(path: try r.text(), units: units)
    case 0x02:
        let id = try r.u64()
        let (w, h) = (Int(try r.u32()), Int(try r.u32()))
        let f = try r.u8()
        guard f <= 1 else { throw CodecError.malformed("unknown sample format \(f)") }
        guard w > 0, h > 0, w <= maxSide, h <= maxSide else { throw CodecError.malformed("a \(w)x\(h) picture") }
        let k = Int(try r.u32())
        guard k <= 64 else { throw CodecError.malformed("\(k) seeds") }
        var seeds: [UInt64] = []
        for _ in 0..<k { seeds.append(try r.u64()) }
        let n = w * h
        guard r.rest == n * 3 * bytesPerSample(f) + n else {
            throw r.rest < n * 3 * bytesPerSample(f) + n ? CodecError.truncated : CodecError.malformed("extra bytes after the hole")
        }
        let rgb = try r.samples(n * 3, f)
        let hole = Array(try r.take(n))
        return .run(RunJob(id: id, w: w, h: h, format: f, seeds: seeds, rgb: rgb, hole: hole))
    case 0x03: return .cancel(try r.u64())
    case 0x04: return .quit
    default: throw CodecError.unknownTag(tag)
    }
}

func encodeRequest(_ q: Request) -> [UInt8] {
    var w = ByteWriter()
    switch q {
    case .load(let path, let units): w.u8(0x01); w.u8(units); w.text(path)
    case .run(let j):
        w.u8(0x02); w.u64(j.id); w.u32(UInt32(j.w)); w.u32(UInt32(j.h)); w.u8(j.format)
        w.u32(UInt32(j.seeds.count)); for s in j.seeds { w.u64(s) }
        w.samples(j.rgb, j.format); w.b += j.hole
    case .cancel(let id): w.u8(0x03); w.u64(id)
    case .quit: w.u8(0x04)
    }
    return w.b
}

func encodeEvent(_ e: Event) -> [UInt8] {
    var w = ByteWriter()
    switch e {
    case .hello(let v): w.u8(0x80); w.u32(v)
    case .ready(let mw, let mh, let d): w.u8(0x81); w.u32(UInt32(mw)); w.u32(UInt32(mh)); w.text(d)
    case .progress(let job, let done, let total): w.u8(0x82); w.u64(job); w.u32(UInt32(done)); w.u32(UInt32(total))
    case .result(let job, let index, let rw, let rh, let f, let rgb):
        w.u8(0x83); w.u64(job); w.u32(UInt32(index)); w.u32(UInt32(rw)); w.u32(UInt32(rh)); w.u8(f); w.samples(rgb, f)
    case .error(let job, let text): w.u8(0x84); w.u64(job); w.text(text)
    case .done(let job, let cancelled): w.u8(0x85); w.u64(job); w.u8(cancelled ? 1 : 0)
    }
    return w.b
}

/// (For the self-test: the engine side reads events.)
func decodeEvent(_ body: [UInt8]) throws -> Event {
    var r = ByteReader(body)
    let tag = try r.u8()
    switch tag {
    case 0x80: return .hello(try r.u32())
    case 0x81: return .ready(w: Int(try r.u32()), h: Int(try r.u32()), description: try r.text())
    case 0x82: return .progress(job: try r.u64(), done: Int(try r.u32()), total: Int(try r.u32()))
    case 0x83:
        let job = try r.u64(), index = Int(try r.u32()), w = Int(try r.u32()), h = Int(try r.u32()), f = try r.u8()
        return .result(job: job, index: index, w: w, h: h, format: f, rgb: try r.samples(w * h * 3, f))
    case 0x84: return .error(job: try r.u64(), text: try r.text())
    case 0x85: return .done(job: try r.u64(), cancelled: try r.u8() != 0)
    default: throw CodecError.unknownTag(tag)
    }
}

// MARK: - stdin / stdout

/// Up to `n` bytes from stdin: fewer only at its end.
func readStdin(_ n: Int) -> [UInt8] {
    var buf = [UInt8](repeating: 0, count: n)
    var got = 0
    while got < n {
        let r = buf.withUnsafeMutableBytes { p -> Int in
            guard let base = p.baseAddress else { return -1 }
            return read(0, base + got, n - got)
        }
        if r > 0 { got += r } else if r < 0 && errno == EINTR { continue } else { break }
    }
    return got == n ? buf : Array(buf[0..<got])
}

/// The next frame's body, `nil` at the end of stdin between frames.
func readFrame() throws -> [UInt8]? {
    let head = readStdin(4)
    if head.isEmpty { return nil }
    guard head.count == 4 else { throw CodecError.truncated }
    var r = ByteReader(head)
    let n = Int(try r.u32())
    guard n > 0 else { throw CodecError.empty }
    guard n <= maxFrame else { throw CodecError.oversize(n) }
    let body = readStdin(n)
    guard body.count == n else { throw CodecError.truncated }
    return body
}

let outLock = NSLock()

func send(_ e: Event) {
    let bytes = frame(encodeEvent(e))
    outLock.lock()
    defer { outLock.unlock() }
    var off = 0
    while off < bytes.count {
        let r = bytes.withUnsafeBytes { p -> Int in
            guard let base = p.baseAddress else { return -1 }
            return write(1, base + off, bytes.count - off)
        }
        if r > 0 { off += r } else if r < 0 && errno == EINTR { continue } else { exit(0) } // (the engine is gone)
    }
}

// MARK: - engines

protocol FillEngine: AnyObject {
    /// The picture size the model takes, 0 x 0 for any.
    var width: Int { get }
    var height: Int { get }
    var summary: String { get }
    /// `rgb`: w*h*3 in 0...1; `hole`: w*h, non-zero = fill. The filled picture, w*h*3 in 0...1.
    func fill(_ rgb: [Float], _ hole: [UInt8], _ w: Int, _ h: Int, seed: UInt64) throws -> [Float]
}

struct HelperError: Error, CustomStringConvertible {
    let description: String
    init(_ s: String) { description = s }
}

/// The test engine (no model): the hole becomes the mean colour of the rest, so a round trip can be checked.
/// `builtin:slow-echo` takes a second per seed, so cancelling can be tried.
final class EchoEngine: FillEngine {
    let width = 0, height = 0
    let delay: TimeInterval
    var summary: String { "builtin:\(delay > 0 ? "slow-echo" : "echo") (the test engine: fills the hole with the mean colour of the rest; no model)" }
    init(delay: TimeInterval = 0) { self.delay = delay }
    func fill(_ rgb: [Float], _ hole: [UInt8], _ w: Int, _ h: Int, seed: UInt64) throws -> [Float] {
        if delay > 0 { Thread.sleep(forTimeInterval: delay) }
        var sum: [Double] = [0, 0, 0]
        var n = 0.0
        for i in 0..<(w * h) where hole[i] == 0 {
            for c in 0..<3 { sum[c] += Double(rgb[i * 3 + c]) }
            n += 1
        }
        let mean = sum.map { Float(n > 0 ? $0 / n : 0.5) }
        var out = rgb
        for i in 0..<(w * h) where hole[i] != 0 { for c in 0..<3 { out[i * 3 + c] = mean[c] } }
        return out
    }
}


/// Where a multi-array's channels, rows and columns are: [N,] C, H, W, or [N,] H, W, C, or H, W (one channel).
struct ArrayLayout {
    let rank: Int
    let channels: Int
    let h: Int
    let w: Int
    let channelsFirst: Bool

    init?(_ s: [Int]) {
        let n = s.count
        rank = n
        if n >= 3, s[n - 3] == 1 || s[n - 3] == 3 {
            channels = s[n - 3]; h = s[n - 2]; w = s[n - 1]; channelsFirst = true
        } else if n >= 3, s[n - 1] == 1 || s[n - 1] == 3 {
            channels = s[n - 1]; h = s[n - 3]; w = s[n - 2]; channelsFirst = false
        } else if n == 2 {
            channels = 1; h = s[0]; w = s[1]; channelsFirst = true
        } else {
            return nil
        }
    }

    /// The element offset of channel `c`, row `y`, column `x` (any batch index 0), given the array's strides.
    func offset(_ st: [Int], _ c: Int, _ y: Int, _ x: Int) -> Int {
        let n = rank
        if n == 2 { return y * st[0] + x * st[1] }
        return channelsFirst ? c * st[n - 3] + y * st[n - 2] + x * st[n - 1] : y * st[n - 3] + x * st[n - 2] + c * st[n - 1]
    }
}

func arrayTypeSupported(_ t: MLMultiArrayDataType) -> Bool { t == .float32 || t == .float16 || t == .double || t == .int32 }

/// Sets every element of `arr` (laid out as `l`) to `get(channel, row, column)`.
func writeArray(_ arr: MLMultiArray, _ l: ArrayLayout, _ get: (Int, Int, Int) -> Float) {
    let type = arr.dataType
    arr.withUnsafeMutableBytes { raw, strides in
        for y in 0..<l.h {
            for x in 0..<l.w {
                for c in 0..<l.channels {
                    let k = l.offset(strides, c, y, x), v = get(c, y, x)
                    switch type {
                    case .float32: raw.storeBytes(of: v, toByteOffset: k * 4, as: Float.self)
                    case .float16: raw.storeBytes(of: floatToHalf(v), toByteOffset: k * 2, as: UInt16.self)
                    case .double: raw.storeBytes(of: Double(v), toByteOffset: k * 8, as: Double.self)
                    default: raw.storeBytes(of: Int32(v.rounded()), toByteOffset: k * 4, as: Int32.self)
                    }
                }
            }
        }
    }
}

/// `put(channel, row, column, value)` for every element of `arr` (laid out as `l`).
func readArray(_ arr: MLMultiArray, _ l: ArrayLayout, _ put: (Int, Int, Int, Float) -> Void) {
    let type = arr.dataType
    arr.withUnsafeBytes { raw in
        let strides = arr.strides.map(\.intValue)
        for y in 0..<l.h {
            for x in 0..<l.w {
                for c in 0..<l.channels {
                    let k = l.offset(strides, c, y, x)
                    let v: Float
                    switch type {
                    case .float32: v = raw.load(fromByteOffset: k * 4, as: Float.self)
                    case .float16: v = halfToFloat(raw.load(fromByteOffset: k * 2, as: UInt16.self))
                    case .double: v = Float(raw.load(fromByteOffset: k * 8, as: Double.self))
                    default: v = Float(raw.load(fromByteOffset: k * 4, as: Int32.self))
                    }
                    put(c, y, x, v)
                }
            }
        }
    }
}

/// One of a model's inputs or outputs that is a picture or a hole.
struct Port {
    enum Kind { case image(MLImageConstraint), array(shape: [Int], type: MLMultiArrayDataType, layout: ArrayLayout) }
    let name: String
    let kind: Kind
    let channels: Int
    let w: Int
    let h: Int

    var text: String {
        switch kind {
        case .image(let c): return "image \"\(name)\" \(w)x\(h) \(fourCC(c.pixelFormatType))"
        case .array(let s, let t, _): return "multi-array \"\(name)\" \(s) \(typeName(t))"
        }
    }

    init?(_ name: String, _ d: MLFeatureDescription) {
        self.name = name
        switch d.type {
        case .image:
            guard let c = d.imageConstraint else { return nil }
            let gray: Set<OSType> = [kCVPixelFormatType_OneComponent8, kCVPixelFormatType_OneComponent16Half, kCVPixelFormatType_OneComponent32Float]
            kind = .image(c); channels = gray.contains(c.pixelFormatType) ? 1 : 3; w = c.pixelsWide; h = c.pixelsHigh
        case .multiArray:
            guard let c = d.multiArrayConstraint, arrayTypeSupported(c.dataType), let l = ArrayLayout(c.shape.map(\.intValue)) else { return nil }
            kind = .array(shape: c.shape.map(\.intValue), type: c.dataType, layout: l); channels = l.channels; w = l.w; h = l.h
        default:
            return nil
        }
    }
}

func fourCC(_ t: OSType) -> String {
    let s = [24, 16, 8, 0].map { Character(UnicodeScalar(UInt8((t >> UInt32($0)) & 0xff))) }
    return String(s).trimmingCharacters(in: .controlCharacters)
}

func typeName(_ t: MLMultiArrayDataType) -> String {
    switch t {
    case .float32: return "float32"
    case .float16: return "float16"
    case .double: return "float64"
    case .int32: return "int32"
    default: return "type \(t.rawValue)"
    }
}

/// The port with `channels` channels; among several, the first whose name has one of `prefer` in it, else the first
/// by name.
func pick(_ ports: [Port], channels: Int, prefer: [String]) -> Port? {
    let c = ports.filter { $0.channels == channels }.sorted { $0.name < $1.name }
    return c.first { p in prefer.contains { p.name.lowercased().contains($0) } } ?? c.first
}

/// The newest change inside `url` (a package is a folder: its own date misses edits deep inside it).
func newestChange(_ url: URL) -> Date {
    let keys: Set<URLResourceKey> = [.contentModificationDateKey]
    var newest = (try? url.resourceValues(forKeys: keys).contentModificationDate) ?? .distantPast
    if let e = FileManager.default.enumerator(at: url, includingPropertiesForKeys: Array(keys)) {
        for case let f as URL in e {
            if let d = try? f.resourceValues(forKeys: keys).contentModificationDate, d > newest { newest = d }
        }
    }
    return newest
}

/// FNV-1a of the model's path, so two models with the same file name compile to different places.
func pathKey(_ s: String) -> String {
    var h: UInt64 = 0xcbf2_9ce4_8422_2325
    for b in s.utf8 { h = (h ^ UInt64(b)) &* 0x100_0000_01b3 }
    return String(h, radix: 16)
}

/// The compiled model for `src`: `src` itself when it is compiled already, else its copy in `cache`, compiled now
/// unless a copy newer than every file of `src` is there.
func compiledModel(_ src: URL, cache: URL, force: Bool) throws -> (URL, String) {
    if src.pathExtension == "mlmodelc" { return (src, "a compiled model") }
    let fm = FileManager.default
    try fm.createDirectory(at: cache, withIntermediateDirectories: true)
    let dst = cache.appendingPathComponent("\(src.deletingPathExtension().lastPathComponent)-\(pathKey(src.standardizedFileURL.path)).mlmodelc")
    if !force, fm.fileExists(atPath: dst.path),
       let built = try? dst.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate, built >= newestChange(src) {
        return (dst, "compiled copy reused")
    }
    let started = Date()
    let tmp = try MLModel.compileModel(at: src)
    try? fm.removeItem(at: dst)
    do { try fm.moveItem(at: tmp, to: dst) } catch { try fm.copyItem(at: tmp, to: dst); try? fm.removeItem(at: tmp) }
    // (the copy's date is when it was compiled: the next load compares it with the source's)
    try? fm.setAttributes([.modificationDate: Date()], ofItemAtPath: dst.path)
    return (dst, String(format: "compiled now in %.1f s", Date().timeIntervalSince(started)))
}

func computeUnits(_ u: UInt8) -> (MLComputeUnits, String) {
    switch u {
    case 1: return (.cpuOnly, "CPU only")
    case 2: return (.cpuAndGPU, "CPU and GPU")
    case 3: return (.cpuAndNeuralEngine, "CPU and Neural Engine")
    default: return (.all, "all")
    }
}

let ciContext = CIContext(options: [.workingColorSpace: NSNull(), .outputColorSpace: NSNull()])

/// A Core ML inpainting model: LaMa's conversion, or anything shaped like it (a picture and a hole in, a picture out).
final class CoreMLEngine: FillEngine {
    let model: MLModel
    let image: Port, mask: Port, output: Port
    let width: Int, height: Int
    let summary: String

    init(path: String, units: UInt8, cache: URL) throws {
        let src = URL(fileURLWithPath: path)
        guard FileManager.default.fileExists(atPath: src.path) else { throw HelperError("no model at \(path)") }
        let (cu, unitsName) = computeUnits(units)
        let cfg = MLModelConfiguration()
        cfg.computeUnits = cu
        var (built, how) = try compiledModel(src, cache: cache, force: false)
        var loaded: MLModel
        do {
            loaded = try MLModel(contentsOf: built, configuration: cfg)
        } catch where how == "compiled copy reused" {
            // a damaged copy: compile again, once
            (built, how) = try compiledModel(src, cache: cache, force: true)
            loaded = try MLModel(contentsOf: built, configuration: cfg)
        }
        model = loaded
        let d = model.modelDescription
        let ins = d.inputDescriptionsByName.compactMap { Port($0.key, $0.value) }
        let outs = d.outputDescriptionsByName.compactMap { Port($0.key, $0.value) }
        let list = { (all: [String: MLFeatureDescription], ports: [Port]) -> String in
            all.keys.sorted().map { k in ports.first { $0.name == k }?.text ?? "\"\(k)\" (\(all[k].map { "\($0.type.rawValue)" } ?? "?"): not a picture)" }
                .joined(separator: "; ")
        }
        var text = "model: \(path) (\(how))\ncompute units: \(unitsName)\n"
        text += "inputs: " + list(d.inputDescriptionsByName, ins) + "\noutputs: " + list(d.outputDescriptionsByName, outs)
        guard let im = pick(ins, channels: 3, prefer: ["image", "img", "input"]) else { throw HelperError("no three-channel picture input\n" + text) }
        guard let mk = pick(ins.filter { $0.name != im.name }, channels: 1, prefer: ["mask", "hole"]) else {
            throw HelperError("no one-channel hole input\n" + text)
        }
        guard let out = pick(outs, channels: 3, prefer: ["output", "result", "inpaint", "image"]) else {
            throw HelperError("no three-channel picture output\n" + text)
        }
        let unknown = d.inputDescriptionsByName.filter { $0.key != im.name && $0.key != mk.name && !$0.value.isOptional }.keys.sorted()
        guard unknown.isEmpty else { throw HelperError("the model also needs inputs this helper can't give: \(unknown)\n" + text) }
        guard im.w > 0, im.h > 0, mk.w == im.w, mk.h == im.h, out.w == im.w || out.w == 0, out.h == im.h || out.h == 0 else {
            throw HelperError("the picture, hole and result aren't one fixed size\n" + text)
        }
        image = im; mask = mk; output = out; width = im.w; height = im.h
        summary = text + "\nuses: picture \"\(im.name)\", hole \"\(mk.name)\" (1 = fill), result \"\(out.name)\""
    }

    func fill(_ rgb: [Float], _ hole: [UInt8], _ w: Int, _ h: Int, seed: UInt64) throws -> [Float] {
        let holeF = hole.map { $0 != 0 ? Float(1) : 0 }
        let inputs: [String: MLFeatureValue] = [
            image.name: try value(image, rgb, 3, w, h),
            mask.name: try value(mask, holeF, 1, w, h),
        ]
        let got = try model.prediction(from: MLDictionaryFeatureProvider(dictionary: inputs))
        guard let v = got.featureValue(for: output.name) else { throw HelperError("the model gave no \"\(output.name)\"") }
        return try picture(v, w, h)
    }

    /// `samples` (w*h*channels in 0...1) as the feature `port` takes.
    func value(_ port: Port, _ samples: [Float], _ channels: Int, _ w: Int, _ h: Int) throws -> MLFeatureValue {
        switch port.kind {
        case .image(let c):
            var cg: CGImage? = nil
            if channels == 3 {
                var rgba = [UInt8](repeating: 255, count: w * h * 4)
                for i in 0..<(w * h) { for k in 0..<3 { rgba[i * 4 + k] = UInt8((min(max(samples[i * 3 + k], 0), 1) * 255).rounded()) } }
                if let p = CGDataProvider(data: Data(rgba) as CFData) {
                    cg = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
                                 space: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                                 bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: p, decode: nil,
                                 shouldInterpolate: false, intent: .defaultIntent)
                }
            } else {
                let g = samples.map { UInt8((min(max($0, 0), 1) * 255).rounded()) }
                if let p = CGDataProvider(data: Data(g) as CFData) {
                    cg = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: w, space: CGColorSpaceCreateDeviceGray(),
                                 bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue), provider: p, decode: nil,
                                 shouldInterpolate: false, intent: .defaultIntent)
                }
            }
            guard let cg else { throw HelperError("couldn't make the picture for \"\(port.name)\"") }
            return try MLFeatureValue(cgImage: cg, constraint: c, options: nil)
        case .array(let shape, let type, let l):
            guard port.w == w, port.h == h else { throw HelperError("\"\(port.name)\" is \(port.w)x\(port.h), the picture \(w)x\(h)") }
            let arr = try MLMultiArray(shape: shape.map { NSNumber(value: $0) }, dataType: type)
            writeArray(arr, l) { c, y, x in samples[(y * w + x) * channels + min(c, channels - 1)] }
            return MLFeatureValue(multiArray: arr)
        }
    }

    /// The model's output as w*h*3 in 0...1.
    func picture(_ v: MLFeatureValue, _ w: Int, _ h: Int) throws -> [Float] {
        var out = [Float](repeating: 0, count: w * h * 3)
        if let pb = v.imageBufferValue {
            let (pw, ph) = (CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb))
            guard pw == w, ph == h else { throw HelperError("the model gave a \(pw)x\(ph) picture for \(w)x\(h)") }
            var rgba = [Float](repeating: 0, count: w * h * 4)
            ciContext.render(CIImage(cvPixelBuffer: pb), toBitmap: &rgba, rowBytes: w * 16, bounds: CGRect(x: 0, y: 0, width: w, height: h),
                             format: .RGBAf, colorSpace: nil)
            for i in 0..<(w * h) { for c in 0..<3 { out[i * 3 + c] = rgba[i * 4 + c] } }
        } else if let arr = v.multiArrayValue {
            guard arrayTypeSupported(arr.dataType), let l = ArrayLayout(arr.shape.map(\.intValue)), l.channels == 3, l.w == w, l.h == h else {
                throw HelperError("the model gave a \(typeName(arr.dataType)) multi-array of shape \(arr.shape) for a \(w)x\(h) picture")
            }
            var top: Float = 0
            readArray(arr, l) { c, y, x, f in
                out[(y * w + x) * 3 + c] = f
                if f > top { top = f }
            }
            // (a model that answers in 0...255)
            if top > 1.5 { for i in 0..<out.count { out[i] /= 255 } }
        } else {
            throw HelperError("the model's \"\(output.name)\" is neither a picture nor a multi-array")
        }
        for i in 0..<out.count {
            guard out[i].isFinite else { throw HelperError("the model gave non-numbers (other compute units may work)") }
            out[i] = min(max(out[i], 0), 1)
        }
        return out
    }
}

// MARK: - serving

func loadEngine(_ path: String, _ units: UInt8, _ cache: URL) throws -> FillEngine {
    switch path {
    case "builtin:echo": return EchoEngine()
    case "builtin:slow-echo": return EchoEngine(delay: 1)
    default: return try CoreMLEngine(path: path, units: units, cache: cache)
    }
}

final class Server {
    let cache: URL
    let idle: TimeInterval
    let lock = NSLock()
    var cancelled = Set<UInt64>()
    var lastActive = Date()
    var busy = 0
    /// (only touched on `work`)
    var engine: FillEngine? = nil
    let work = DispatchQueue(label: "lcc-remove.work")

    init(cache: URL, idleMinutes: Double) {
        self.cache = cache
        idle = idleMinutes * 60
    }

    func begin() { lock.lock(); busy += 1; lastActive = Date(); lock.unlock() }
    func end() { lock.lock(); busy -= 1; lastActive = Date(); lock.unlock() }
    func isCancelled(_ job: UInt64) -> Bool { lock.lock(); defer { lock.unlock() }; return cancelled.contains(job) }

    func serve() -> Never {
        signal(SIGPIPE, SIG_IGN)
        send(.hello(protocolVersion))
        if idle > 0 {
            Thread.detachNewThread { [self] in
                while true {
                    Thread.sleep(forTimeInterval: 5)
                    lock.lock()
                    let quiet = busy == 0 && Date().timeIntervalSince(lastActive) > idle
                    lock.unlock()
                    // (the engine starts a new helper when it needs one again)
                    if quiet { exit(0) }
                }
            }
        }
        while true {
            let body: [UInt8]
            do {
                guard let b = try readFrame() else { exit(0) }
                body = b
            } catch {
                // a broken stream can't be put back in step
                log("\(error)")
                exit(65)
            }
            lock.lock(); lastActive = Date(); lock.unlock()
            let request: Request
            do {
                request = try decodeRequest(body)
            } catch {
                // the job a bad Run was for, so the engine isn't left waiting for it
                var r = ByteReader(body)
                let job = body.first == 0x02 ? ((try? r.take(1)).flatMap { _ in try? r.u64() } ?? 0) : 0
                send(.error(job: job, text: "bad request: \(error)"))
                continue
            }
            switch request {
            case .quit: exit(0)
            case .cancel(let job): lock.lock(); cancelled.insert(job); lock.unlock()
            case .load(let path, let units):
                begin()
                work.async { [self] in
                    defer { end() }
                    do {
                        let e = try autoreleasepool { try loadEngine(path, units, cache) }
                        engine = e
                        send(.ready(w: e.width, h: e.height, description: e.summary))
                    } catch {
                        engine = nil
                        send(.error(job: 0, text: "couldn't load the model: \(error)"))
                    }
                }
            case .run(let job):
                begin()
                work.async { [self] in
                    defer { end(); lock.lock(); cancelled.remove(job.id); lock.unlock() }
                    run(job)
                }
            }
        }
    }

    func run(_ job: RunJob) {
        guard let engine else { send(.error(job: job.id, text: "no model is loaded")); return }
        if engine.width > 0, job.w != engine.width || job.h != engine.height {
            send(.error(job: job.id, text: "the model takes \(engine.width)x\(engine.height), not \(job.w)x\(job.h)"))
            return
        }
        let seeds = job.seeds.isEmpty ? [0] : job.seeds
        for (i, seed) in seeds.enumerated() {
            if isCancelled(job.id) { send(.done(job: job.id, cancelled: true)); return }
            do {
                let out = try autoreleasepool { try engine.fill(job.rgb, job.hole, job.w, job.h, seed: seed) }
                send(.result(job: job.id, index: i, w: job.w, h: job.h, format: job.format, rgb: out))
            } catch {
                send(.error(job: job.id, text: "\(error)"))
                return
            }
            send(.progress(job: job.id, done: i + 1, total: seeds.count))
        }
        send(.done(job: job.id, cancelled: false))
    }
}

// MARK: - self-test (no model)

func selftest() -> Never {
    var checks = 0
    func check(_ ok: Bool, _ what: String) {
        checks += 1
        if !ok { log("selftest failed: \(what)"); exit(1) }
    }
    // half floats
    check(floatToHalf(1) == 0x3c00 && floatToHalf(0.5) == 0x3800 && floatToHalf(0) == 0, "half constants")
    var worst: Float = 0
    for k in 0...4096 { let x = Float(k) / 4096; worst = max(worst, abs(halfToFloat(floatToHalf(x)) - x)) }
    check(worst <= 1.0 / 2048, "half round trip within half a step (\(worst))")

    // a synthetic picture with a hole in the middle
    let (w, h) = (37, 23)
    var rgb = [Float](repeating: 0, count: w * h * 3)
    var hole = [UInt8](repeating: 0, count: w * h)
    for y in 0..<h {
        for x in 0..<w {
            let i = y * w + x
            rgb[i * 3] = Float(x) / Float(w - 1); rgb[i * 3 + 1] = Float(y) / Float(h - 1); rgb[i * 3 + 2] = 0.25
            if abs(x - w / 2) < 5 && abs(y - h / 2) < 4 { hole[i] = 255 }
        }
    }
    for f: UInt8 in [0, 1] {
        let job = RunJob(id: 0x0123_4567_89ab_cdef, w: w, h: h, format: f, seeds: [1, 2, 3], rgb: rgb, hole: hole)
        let bytes = frame(encodeRequest(.run(job)))
        guard let (body, used) = try? unframe(bytes), case .run(let back)? = try? decodeRequest(body) else { check(false, "run round trip (format \(f))"); continue }
        check(used == bytes.count, "a frame is read whole")
        check(back.id == job.id && back.w == w && back.h == h && back.seeds == job.seeds && back.hole == hole, "run fields (format \(f))")
        let step: Float = f == 0 ? 0.5 / 255 + 1e-6 : 1.0 / 2048
        check(zip(back.rgb, rgb).allSatisfy { abs($0 - $1) <= step }, "run samples (format \(f))")
        // truncated: one byte short, in the body and in the frame
        check((try? decodeRequest(Array(body.dropLast()))) == nil, "a short run is refused")
        if case .truncated? = { () -> CodecError? in do { _ = try unframe(Array(bytes.dropLast())); return nil } catch { return error as? CodecError } }() {
            check(true, "")
        } else {
            check(false, "a short frame is refused as truncated")
        }
        // the test engine through the codec both ways
        let out = (try? EchoEngine().fill(back.rgb, back.hole, w, h, seed: 1)) ?? []
        let ev = frame(encodeEvent(.result(job: job.id, index: 2, w: w, h: h, format: f, rgb: out)))
        guard let (eb, _) = try? unframe(ev), case .result(let j, let index, let rw, let rh, _, let got)? = try? decodeEvent(eb) else {
            check(false, "result round trip (format \(f))"); continue
        }
        check(j == job.id && index == 2 && rw == w && rh == h, "result fields")
        var kept = true, filled = true
        for i in 0..<(w * h) {
            for c in 0..<3 {
                if hole[i] == 0 { kept = kept && abs(got[i * 3 + c] - rgb[i * 3 + c]) <= step * 2 }
                else { filled = filled && abs(got[i * 3 + c] - got[(h / 2 * w + w / 2) * 3 + c]) <= step }
            }
        }
        check(kept, "the test engine keeps what isn't the hole")
        check(filled, "the test engine fills the hole with one colour")
    }
    // oversize, empty, unknown
    var big = ByteWriter(); big.u32(UInt32(maxFrame + 1)); big.b += [0x04]
    if case .oversize? = { () -> CodecError? in do { _ = try unframe(big.b); return nil } catch { return error as? CodecError } }() {
        check(true, "")
    } else {
        check(false, "an oversize frame is refused")
    }
    check((try? unframe([0, 0, 0, 0])) == nil, "an empty frame is refused")
    check((try? decodeRequest([0x7f])) == nil, "an unknown request is refused")
    // the other messages
    for q in [Request.load(path: "/tmp/m.mlpackage", units: 2), .cancel(7), .quit] {
        guard let back = try? decodeRequest(encodeRequest(q)) else { check(false, "message round trip"); continue }
        switch (q, back) {
        case (.load(let a, let u), .load(let b, let v)): check(a == b && u == v, "load round trip")
        case (.cancel(let a), .cancel(let b)): check(a == b, "cancel round trip")
        case (.quit, .quit): check(true, "")
        default: check(false, "message round trip")
        }
    }
    print("lcc-remove selftest: ok (\(checks) checks)")
    exit(0)
}

// MARK: - main

func argument(_ name: String) -> String? {
    let a = CommandLine.arguments
    guard let i = a.firstIndex(of: name), i + 1 < a.count else { return nil }
    return a[i + 1]
}

let args = CommandLine.arguments
if args.contains("--selftest") { selftest() }
guard let cachePath = argument("--cache") else {
    log("usage: lcc-remove --serve --cache <dir> [--idle-minutes N] | --describe <model> --cache <dir> [--units all|cpu|gpu|ane] | --selftest")
    exit(64)
}
let cache = URL(fileURLWithPath: cachePath)
if let model = argument("--describe") {
    let units: UInt8 = ["all": 0, "cpu": 1, "gpu": 2, "ane": 3][argument("--units") ?? "all"] ?? 0
    do {
        let e = try loadEngine(model, units, cache)
        print(e.summary)
        print("input size: \(e.width)x\(e.height)")
        exit(0)
    } catch {
        log("\(error)")
        exit(70)
    }
}
guard args.contains("--serve") else { log("nothing to do: pass --serve, --describe or --selftest"); exit(64) }
Server(cache: cache, idleMinutes: argument("--idle-minutes").flatMap(Double.init) ?? 5).serve()
