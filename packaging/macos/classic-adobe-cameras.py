#!/usr/bin/python3
"""LightCraft Classic: read Camera Raw's per-camera exposure data from the Adobe DNG Converter installed on this Mac.

usage: classic-adobe-cameras.py [--app "/Applications/Adobe DNG Converter.app"] [-o <output.json>] [--quiet]

Camera Raw gives every camera a baseline exposure (and noise and sharpness) and adjusts it per raw format: Fujifilm
raws by the RAF's own RawExposureBias, Canon CR3 raws by ISO and by the raw's white level. Adobe keeps none of this in a
data file: the values are compiled into the converter. This tool reads the converter's arm64 code in place (it is
never copied or changed) and runs the few functions that hold the values through a small arm64 interpreter:

- SetModelInfo for every camera the converter knows: name, BaselineExposure, BaselineNoise, BaselineSharpness;
- FindModelID's name tests: the Exif make/model strings that pick each camera (each one checked by running it);
- ReadFuji's bias rule: which Fujifilm bodies add (offset - RawExposureBias), and the offset;
- ReadCanonCR3's ISO steps and white-level rule: the step per ISO and the nominal white level of each Canon body.

It writes ~/Library/Application Support/LightCraft Classic/adobe-cameras.json (or -o), which the app reads at run time
(crates/engine/src/adobe_cameras.rs; LIGHTCRAFT_ADOBE_CAMERAS names another file). The values are Adobe's: they stay
on this Mac and are never part of the repository or of a packaged app. Without the file the app uses the values we
measured ourselves for the cameras we tested. Needs only the Python standard library (the system /usr/bin/python3).
"""
import argparse
import json
import math
import os
import struct
import sys
import tempfile
import time

FORMAT = "lightcraft-classic-adobe-cameras"
VERSION = 1
DEFAULT_APP = "/Applications/Adobe DNG Converter.app"
DEFAULT_OUT = "~/Library/Application Support/LightCraft Classic/adobe-cameras.json"

SYM_FIND = "__Z11FindModelIDRK7cr_exifRK9cr_shared"
SYM_SET = "__Z12SetModelInfoR7cr_hostR11cr_negative13CameraModelID"
SYM_CRYPT = "__Z11CryptStringPKcPcb"
SYM_FUJI = "__Z8ReadFujiR7cr_hostR10dng_streamR7cr_info"
SYM_CR3 = "__Z12ReadCanonCR3R7cr_hostR10dng_streamR7cr_info"
SYM_ISO = "__ZNK11cr_negative14ISOSpeedRatingEv"
SYM_WHITE = "__ZL36AdjustBaselineExposureForWhiteLevelsR11cr_negativejjd"
SYM_SR_GET = "__ZNK13dng_srational9As_real64Ev"
SYM_SR_SET = "__ZN13dng_srational10Set_real64Edi"
NAME_TESTS = {
    "__ZNK10dng_string7MatchesEPKcb": "is",
    "__ZNK10dng_string10StartsWithEPKcb": "starts",
}
# cr_shared: the camera's model id, as FindModelID returned it
MODEL_OFF = 0xCC8
# cr_negative: BaselineNoise, BaselineExposure, BaselineSharpness (dng_urational/srational); UniqueCameraModel string
NEG_NOISE, NEG_EXPOSURE, NEG_SHARPNESS, NEG_UNIQUE = 0xF0, 0x138, 0x140, 0x10
# ISOs the Canon ISO rule is sampled at (a step applies from its ISO up)
CANON_ISOS = [50, 64, 80, 100, 125, 160, 200, 250, 320, 400, 500, 640, 800, 1000, 1250, 1600, 2000, 2500, 3200, 4000,
              5000, 6400, 8000, 10000, 12800, 16000, 20000, 25600, 32000, 40000, 51200, 64000, 80000, 102400, 204800,
              409600, 819200]
# Exif makes to try a name test with, by the first word of Adobe's camera name
MAKES = {
    "Canon": ["Canon"], "Fujifilm": ["FUJIFILM"], "Sony": ["SONY"], "Nikon": ["NIKON CORPORATION", "NIKON"],
    "Olympus": ["OLYMPUS IMAGING CORP.", "OLYMPUS CORPORATION", "OM Digital Solutions"], "OM": ["OM Digital Solutions"],
    "Panasonic": ["Panasonic"], "Leica": ["LEICA CAMERA AG", "Leica Camera AG", "LEICA"], "Pentax": ["PENTAX", "RICOH IMAGING COMPANY, LTD."],
    "Ricoh": ["RICOH", "RICOH IMAGING COMPANY, LTD."], "Hasselblad": ["Hasselblad"], "Sigma": ["SIGMA"], "Samsung": ["SAMSUNG"],
    "Kodak": ["EASTMAN KODAK COMPANY", "Kodak"], "Minolta": ["MINOLTA CO.,LTD", "Minolta"], "Konica": ["KONICA MINOLTA"],
    "Epson": ["SEIKO EPSON CORP."], "Phase": ["Phase One"], "Leaf": ["Leaf"], "Mamiya": ["Mamiya"], "DJI": ["DJI"],
}


class Stop(Exception):
    pass


# ------------------------------------------------------------------------------------------------ Mach-O image
class Image:
    """The arm64 slice of a Mach-O file: segments, local symbols and the names of the stubs it calls through."""

    def __init__(self, path):
        with open(path, "rb") as f:
            raw = f.read()
        if struct.unpack_from(">I", raw, 0)[0] == 0xCAFEBABE:  # universal binary
            n = struct.unpack_from(">I", raw, 4)[0]
            for i in range(n):
                cputype, _, off, size, _ = struct.unpack_from(">5I", raw, 8 + 20 * i)
                if cputype == 0x0100000C:  # CPU_TYPE_ARM64
                    raw = raw[off:off + size]
                    break
            else:
                raise Stop("no arm64 code in " + path)
        if struct.unpack_from("<I", raw, 0)[0] != 0xFEEDFACF:
            raise Stop("not a 64-bit Mach-O file: " + path)
        self.d = raw
        ncmds = struct.unpack_from("<I", raw, 16)[0]
        p = 32
        self.segs = []
        self.stubs = None
        symoff = nsyms = stroff = 0
        self.indirect = 0
        for _ in range(ncmds):
            cmd, sz = struct.unpack_from("<2I", raw, p)
            if cmd == 0x19:  # LC_SEGMENT_64
                vmaddr, vmsize, fileoff, filesize = struct.unpack_from("<4Q", raw, p + 24)
                nsect = struct.unpack_from("<I", raw, p + 64)[0]
                self.segs.append((vmaddr, fileoff, filesize))
                for s in range(nsect):
                    q = p + 72 + 80 * s
                    if raw[q:q + 16].rstrip(b"\0") == b"__stubs":
                        addr, size = struct.unpack_from("<2Q", raw, q + 32)
                        r1, r2 = struct.unpack_from("<2I", raw, q + 68)
                        self.stubs = (addr, size, r1, r2)
            elif cmd == 0x2:  # LC_SYMTAB
                symoff, nsyms, stroff, _ = struct.unpack_from("<4I", raw, p + 8)
            elif cmd == 0xB:  # LC_DYSYMTAB
                self.indirect = struct.unpack_from("<I", raw, p + 8 + 4 * 12)[0]
            p += sz
        self.sym = {}
        self.addr2sym = {}

        def name_at(strx):
            e = raw.index(b"\0", stroff + strx)
            return raw[stroff + strx:e].decode("latin1")

        for i in range(nsyms):
            strx, ntype, _, _, val = struct.unpack_from("<IBBHQ", raw, symoff + 16 * i)
            if ntype & 0x0E == 0x0E and val:  # N_SECT
                nm = name_at(strx)
                self.sym.setdefault(nm, val)
                self.addr2sym.setdefault(val, nm)
        if self.stubs:
            a, size, r1, r2 = self.stubs
            for i in range(size // max(r2, 1)):
                idx = struct.unpack_from("<I", raw, self.indirect + 4 * (r1 + i))[0]
                if idx & 0xC0000000:
                    continue
                self.addr2sym[a + i * r2] = name_at(struct.unpack_from("<I", raw, symoff + 16 * idx)[0])
        self.starts = sorted(self.addr2sym)

    def need(self, name):
        if name not in self.sym:
            raise Stop("symbol not found: " + name)
        return self.sym[name]

    def end_of(self, addr):
        """The address of the next symbol after `addr` (the end of the function there)."""
        lo, hi = 0, len(self.starts)
        while lo < hi:
            mid = (lo + hi) // 2
            if self.starts[mid] <= addr:
                lo = mid + 1
            else:
                hi = mid
        return self.starts[lo] if lo < len(self.starts) else addr + 0x10000

    def read(self, a, n):
        for vm, fo, fs in self.segs:
            if vm <= a < vm + fs and fs:
                o = a - vm + fo
                return self.d[o:o + n]
        return None

    def word(self, a):
        return struct.unpack("<I", self.read(a, 4))[0]


# ------------------------------------------------------------------------------------------------ arm64 interpreter
M64 = (1 << 64) - 1


def sx(v, bits):
    v &= (1 << bits) - 1
    return v - (1 << bits) if v >> (bits - 1) else v


def ror(v, r, w):
    r %= w
    return ((v >> r) | (v << (w - r))) & ((1 << w) - 1)


def bitmask(n, imms, immr, w):
    ln = (n << 6 | (~imms & 0x3F)).bit_length() - 1
    esize = 1 << ln
    s, r = imms & (esize - 1), immr & (esize - 1)
    pat = ror((1 << (s + 1)) - 1, r, esize)
    out = 0
    for i in range(w // esize):
        out |= pat << (i * esize)
    return out


def d2b(f):
    return struct.unpack("<Q", struct.pack("<d", f))[0]


def b2d(b):
    return struct.unpack("<d", struct.pack("<Q", b & M64))[0]


def vfp8(imm8):  # VFPExpandImm (double)
    s, b6 = imm8 >> 7, (imm8 >> 6) & 1
    e = ((1 - b6) << 10) | ((b6 * 0xFF) << 2) | ((imm8 >> 4) & 3)
    return (s << 63) | (e << 52) | ((imm8 & 0xF) << 48)


def adr_imm(w):
    return sx(((w >> 5) & 0x7FFFF) << 2 | (w >> 29) & 3, 21)


def bl_target(pc, w):
    return pc + 4 * sx(w & 0x3FFFFFF, 26) if (w >> 26) == 0b100101 else None


def ldr_imm(w, size):
    """(rt, rn, byte offset) of an LDR Wt/Xt, [Xn, #imm] (size 4 or 8), else None."""
    want = 0xB9400000 if size == 4 else 0xF9400000
    if (w & 0xFFC00000) != want:
        return None
    return w & 31, (w >> 5) & 31, ((w >> 10) & 0xFFF) * size


def cond_target(pc, w):
    """Target of a B.cond / CBZ / CBNZ / TBZ / TBNZ / B at `pc`, else None."""
    if (w & 0xFF000010) == 0x54000000 or (w & 0x7E000000) == 0x34000000:
        return pc + 4 * sx((w >> 5) & 0x7FFFF, 19)
    if (w & 0x7E000000) == 0x36000000:
        return pc + 4 * sx((w >> 5) & 0x3FFF, 14)
    if (w >> 26) == 0b000101:
        return pc + 4 * sx(w & 0x3FFFFFF, 26)
    return None


class Emu:
    NEG, EXIF, SHARED, HOST, STACK, HEAP = 0x500000000, 0x600000000, 0x680000000, 0x700000000, 0x7F0000000, 0x900000000

    def __init__(s, img, exact=False):
        s.img = img
        s.x = [0] * 32
        s.v = [0] * 32
        s.sp = s.STACK
        s.mem = {}
        s.flags = (0, 0, 0, 0)
        s.strings = {}
        s.fields = {}
        s.heap = s.HEAP
        s.steps = 0
        s.iso = 100
        s.exact = exact  # keep rationals unrounded (for reading a formula back from its result)
        s.inline = set()
        s.crypt_key = None
        s.fill = None  # (start, end, byte): memory that reads as this byte unless written

    def r(s, n, sp=False):
        return s.sp if (n == 31 and sp) else (0 if n == 31 else s.x[n])

    def w(s, n, val, sp=False):
        if n == 31:
            if sp:
                s.sp = val & M64
            return
        s.x[n] = val & M64

    def load(s, a, n):
        out = bytearray()
        for i in range(n):
            b = s.mem.get(a + i)
            if b is None:
                if s.fill and s.fill[0] <= a + i < s.fill[1]:
                    b = s.fill[2]
                else:
                    c = s.img.read(a + i, 1)
                    b = c[0] if c else 0
            out.append(b)
        return int.from_bytes(bytes(out), "little")

    def store(s, a, n, val):
        for i in range(n):
            s.mem[a + i] = (val >> (8 * i)) & 0xFF

    def cstr_at(s, a):
        out = bytearray()
        while len(out) < 4096:
            c = s.load(a, 1)
            if c == 0:
                break
            out.append(c)
            a += 1
        return out.decode("latin1")

    def alloc_cstr(s, txt):
        a = s.heap
        s.heap += len(txt) + 16
        for i, c in enumerate(txt.encode("latin1") + b"\0"):
            s.mem[a + i] = c
        return a

    def cond(s, c):
        n, z, cf, v = s.flags
        r = {0: z, 1: z, 2: cf, 3: cf, 4: n, 5: n, 6: v, 7: v, 8: cf and not z, 9: cf and not z, 10: n == v, 11: n == v,
             12: (not z) and n == v, 13: (not z) and n == v, 14: 1, 15: 1}[c]
        if c & 1 and c != 15:
            r = not r
        return bool(r)

    def subflags(s, a, b, bits):
        mask = (1 << bits) - 1
        a &= mask
        b &= mask
        res = (a - b) & mask
        s.flags = (res >> (bits - 1), int(res == 0), int(a >= b), int(((a ^ b) & (a ^ res)) >> (bits - 1) & 1))
        return res

    def addflags(s, a, b, bits):
        mask = (1 << bits) - 1
        a &= mask
        b &= mask
        full = a + b
        res = full & mask
        s.flags = (res >> (bits - 1), int(res == 0), int(full > mask), int((~(a ^ b) & (a ^ res)) >> (bits - 1) & 1))
        return res

    def shift(s, v, t, amt, bits):
        mask = (1 << bits) - 1
        v &= mask
        if t == 0:
            return (v << amt) & mask
        if t == 1:
            return v >> amt
        if t == 2:
            return (sx(v, bits) >> amt) & mask
        return ror(v, amt, bits)

    # calls into the converter's helpers are answered here; anything else returns 0
    def call(s, tgt, ret):
        name = s.img.addr2sym.get(tgt, "")
        x0, x1, x2 = s.x[0], s.x[1], s.x[2]
        st = s.strings

        def setret(v):
            s.x[0] = v & M64

        def ci(a, case):
            return a if case else a.lower()

        if name in ("__ZN10dng_string9Set_ASCIIEPKc", "__ZN10dng_string3SetEPKc"):
            st[x0] = s.cstr_at(x1)
        elif name == "__ZN10dng_string6AppendEPKc":
            st[x0] = st.get(x0, "") + s.cstr_at(x1)
        elif name in ("__ZN10dng_string18TrimTrailingBlanksEv", "__ZN10dng_string17TrimLeadingBlanksEv"):
            st[x0] = st.get(x0, "").strip()
        elif name == "__ZN10dng_stringC1ERKS_":
            st[x0] = st.get(x1, "")
        elif name == "__ZNK10dng_string3GetEv":
            setret(s.alloc_cstr(st.get(x0, "")))
        elif name == "__ZNK10dng_string7IsEmptyEv":
            setret(int(st.get(x0, "") == ""))
        elif name == "__ZNK10dng_string7MatchesEPKcb":
            setret(int(ci(st.get(x0, ""), x2 & 1) == ci(s.cstr_at(x1), x2 & 1)))
        elif name == "__ZNK10dng_string10StartsWithEPKcb":
            setret(int(ci(st.get(x0, ""), x2 & 1).startswith(ci(s.cstr_at(x1), x2 & 1))))
        elif name == "__ZNK10dng_string8EndsWithEPKcb":
            setret(int(ci(st.get(x0, ""), x2 & 1).endswith(ci(s.cstr_at(x1), x2 & 1))))
        elif name == "__ZNK10dng_string8ContainsEPKcbPi":
            hay, nd = ci(st.get(x0, ""), x2 & 1), ci(s.cstr_at(x1), x2 & 1)
            i = hay.find(nd)
            if s.x[3]:
                s.store(s.x[3], 4, i & 0xFFFFFFFF)
            setret(int(i >= 0))
        elif name == "__ZN11cr_negative4ExifEv":
            setret(s.EXIF)
        elif name in (SYM_SR_SET, "__ZN13dng_urational10Set_real64Edj"):
            den = x1 & 0xFFFFFFFF
            val = b2d(s.v[0])
            if s.exact or den == 0:
                q = val
            else:
                num = math.floor(val * den + 0.5) if val >= 0 or "urational" in name else -math.floor(-val * den + 0.5)
                q = num / den
            s.fields[x0 - s.NEG] = q
        elif name in (SYM_SR_GET, "__ZNK13dng_urational9As_real64Ev"):
            s.v[0] = d2b(s.fields.get(x0 - s.NEG, 0.0))
        elif name == "__ZN12dng_negative14SetShadowScaleERK13dng_urational":
            pass
        elif name == "_log":
            v = b2d(s.v[0])
            s.v[0] = d2b(math.log(v) if v > 0 else float("-inf"))
        elif name == "_log2":
            v = b2d(s.v[0])
            s.v[0] = d2b(math.log2(v) if v > 0 else float("-inf"))
        elif name == "_exp2":
            s.v[0] = d2b(2.0 ** b2d(s.v[0]))
        elif name == SYM_ISO:
            setret(s.iso)
        elif name == "__ZNK12dng_negative12ProfileCountEv":
            setret(1)
        elif name == SYM_CRYPT:
            if s.crypt_key is None:
                raise Stop("CryptString's key table not found in this converter")
            src, dec = s.cstr_at(x0), not (x2 & 1)
            key = [s.load(s.crypt_key + 4 * i, 4) for i in range(8)]
            out = []
            for i, ch in enumerate(src.encode("latin1")):
                c = sx(ch, 8)
                if c >= 0x20:
                    c = ((c + key[i & 7] - 0x20) % 96 + 0x20) if dec else ((c - key[i & 7] + 0x40) % 96 + 0x20)
                out.append(c & 0xFF)
            for i, c in enumerate(out + [0]):
                s.mem[x1 + i] = c
            setret(x1)
        elif name in ("___stack_chk_fail", "__Z15Throw_dng_erroriPKcS0_b", "__Unwind_Resume", "___cxa_throw"):
            raise Stop("abort: " + name)
        else:
            setret(0)
        s.pc = ret

    def run(s, entry, stop=0xDEAD0000, maxsteps=200000, within=None):
        """Run from `entry` until the pc reaches `stop` (a return to the sentinel by default) or leaves `within`."""
        s.pc = entry
        s.x[30] = 0xDEAD0000
        while s.pc != stop:
            if within and not (within[0] <= s.pc < within[1]):
                return s.pc
            s.steps += 1
            if s.steps > maxsteps:
                raise Stop("step limit")
            s.step()
        return s.pc

    def step(s):
        pc = s.pc
        w = s.img.word(pc)
        nxt = pc + 4
        rd, rn, rm = w & 31, (w >> 5) & 31, (w >> 16) & 31
        bits = 64 if w >> 31 else 32
        mask = (1 << bits) - 1
        if (w & 0x9F000000) == 0x90000000:  # ADRP
            s.w(rd, (pc & ~0xFFF) + (adr_imm(w) << 12))
        elif (w & 0x9F000000) == 0x10000000:  # ADR
            s.w(rd, pc + adr_imm(w))
        elif (w & 0x1F000000) == 0x11000000:  # ADD/SUB (immediate)
            op, setf = (w >> 30) & 1, (w >> 29) & 1
            imm = ((w >> 10) & 0xFFF) << (12 if (w >> 22) & 1 else 0)
            a = s.r(rn, sp=True) & mask
            if setf:
                s.w(rd, s.subflags(a, imm, bits) if op else s.addflags(a, imm, bits))
            else:
                s.w(rd, ((a - imm) if op else (a + imm)) & mask, sp=True)
        elif (w & 0x1F200000) == 0x0B000000:  # ADD/SUB (shifted register)
            op, setf = (w >> 30) & 1, (w >> 29) & 1
            b = s.shift(s.r(rm), (w >> 22) & 3, (w >> 10) & 0x3F, bits)
            a = s.r(rn) & mask
            if setf:
                res = s.subflags(a, b, bits) if op else s.addflags(a, b, bits)
            else:
                res = ((a - b) if op else (a + b)) & mask
            s.w(rd, res)
        elif (w & 0x1F200000) == 0x0B200000:  # ADD/SUB (extended register)
            op, setf, opt, sh = (w >> 30) & 1, (w >> 29) & 1, (w >> 13) & 7, (w >> 10) & 7
            v = s.r(rm)
            v = [v & 0xFF, v & 0xFFFF, v & 0xFFFFFFFF, v, sx(v, 8), sx(v, 16), sx(v, 32), v][opt]
            b = (v << sh) & mask
            a = s.r(rn, sp=True) & mask
            if setf:
                s.w(rd, s.subflags(a, b, bits) if op else s.addflags(a, b, bits))
            else:
                s.w(rd, ((a - b) if op else (a + b)) & mask, sp=True)
        elif (w & 0x1F800000) == 0x12000000:  # logical (immediate)
            opc = (w >> 29) & 3
            imm = bitmask((w >> 22) & 1, (w >> 10) & 0x3F, (w >> 16) & 0x3F, bits)
            a = s.r(rn) & mask
            res = [a & imm, a | imm, a ^ imm, a & imm][opc]
            if opc == 3:
                s.flags = (res >> (bits - 1), int(res == 0), 0, 0)
                s.w(rd, res)
            else:
                s.w(rd, res, sp=True)
        elif (w & 0x1F000000) == 0x0A000000:  # logical (shifted register)
            opc = (w >> 29) & 3
            b = s.shift(s.r(rm), (w >> 22) & 3, (w >> 10) & 0x3F, bits)
            if (w >> 21) & 1:
                b = ~b & mask
            a = s.r(rn) & mask
            res = [a & b, a | b, a ^ b, a & b][opc]
            if opc == 3:
                s.flags = (res >> (bits - 1), int(res == 0), 0, 0)
            s.w(rd, res)
        elif (w & 0x1F800000) == 0x12800000:  # move wide
            opc, hw = (w >> 29) & 3, (w >> 21) & 3
            imm = ((w >> 5) & 0xFFFF) << (16 * hw)
            if opc == 0:
                s.w(rd, ~imm & mask)
            elif opc == 2:
                s.w(rd, imm)
            elif opc == 3:
                s.w(rd, (s.r(rd) & ~(0xFFFF << (16 * hw)) | imm) & mask)
        elif (w & 0x1F800000) == 0x13000000:  # bitfield
            opc, immr, imms = (w >> 29) & 3, (w >> 16) & 0x3F, (w >> 10) & 0x3F
            src = s.r(rn) & mask
            if imms >= immr:
                width = imms - immr + 1
                fld, pos = (src >> immr) & ((1 << width) - 1), 0
            else:
                width = imms + 1
                fld, pos = src & ((1 << width) - 1), bits - immr
            if opc == 0:
                res = (sx(fld, width) << pos) & mask
            elif opc == 2:
                res = (fld << pos) & mask
            else:
                m = ((1 << width) - 1) << pos
                res = (s.r(rd) & ~m | (fld << pos)) & mask
            s.w(rd, res)
        elif (w & 0x1FE00000) == 0x1A800000:  # CSEL family
            op, o2 = (w >> 30) & 1, (w >> 10) & 3
            if s.cond((w >> 12) & 15):
                res = s.r(rn)
            else:
                b = s.r(rm) & mask
                res = [b, b + 1, ~b, -b][op * 2 + o2]
            s.w(rd, res & mask)
        elif (w & 0x1FE00000) == 0x1A400000:  # CCMP/CCMN
            if s.cond((w >> 12) & 15):
                b = rm if (w >> 11) & 1 else s.r(rm)
                (s.subflags if (w >> 30) & 1 else s.addflags)(s.r(rn), b, bits)
            else:
                f = w & 15
                s.flags = (f >> 3 & 1, f >> 2 & 1, f >> 1 & 1, f & 1)
        elif (w & 0x1F000000) == 0x1B000000:  # MADD/MSUB/SMADDL/UMADDL
            op31, o0, ra = (w >> 21) & 7, (w >> 15) & 1, (w >> 10) & 31
            a, b, c = s.r(rn), s.r(rm), s.r(ra)
            if op31 == 0:
                p = (a & mask) * (b & mask)
            elif op31 == 1:
                p = sx(a, 32) * sx(b, 32)
            elif op31 == 5:
                p = (a & 0xFFFFFFFF) * (b & 0xFFFFFFFF)
            else:
                raise Stop("multiply %08x at %x" % (w, pc))
            s.w(rd, (c - p if o0 else c + p) & mask)
        elif (w & 0x7FE0F000) == 0x1AC02000:  # LSLV/LSRV/ASRV/RORV
            s.w(rd, s.shift(s.r(rn), (w >> 10) & 3, s.r(rm) % bits, bits))
        elif (w & 0x7FE0F800) == 0x1AC00800:  # UDIV/SDIV
            a, b = s.r(rn) & mask, s.r(rm) & mask
            signed = (w >> 10) & 1
            if signed:
                a, b = sx(a, bits), sx(b, bits)
            q = 0 if b == 0 else (int(a / b) if signed else a // b)
            s.w(rd, q & mask)
        elif (w >> 26) & 0x1F == 0b00101:  # B / BL
            tgt = pc + 4 * sx(w & 0x3FFFFFF, 26)
            if w >> 31:
                if tgt in s.inline:
                    s.x[30] = nxt
                    nxt = tgt
                else:
                    s.call(tgt, nxt)
                    return
            else:
                nxt = tgt
        elif (w & 0xFF000010) == 0x54000000:  # B.cond
            if s.cond(w & 15):
                nxt = pc + 4 * sx((w >> 5) & 0x7FFFF, 19)
        elif (w & 0x7E000000) == 0x34000000:  # CBZ/CBNZ
            if ((s.r(rd) & mask) == 0) != bool((w >> 24) & 1):
                nxt = pc + 4 * sx((w >> 5) & 0x7FFFF, 19)
        elif (w & 0x7E000000) == 0x36000000:  # TBZ/TBNZ
            bit = (w >> 31) << 5 | (w >> 19) & 31
            if ((s.r(rd) >> bit) & 1) == ((w >> 24) & 1):
                nxt = pc + 4 * sx((w >> 5) & 0x3FFF, 14)
        elif (w & 0xFFFFFC1F) in (0xD61F0000, 0xD65F0000):  # BR / RET
            nxt = s.r(rn)
        elif (w & 0xFFFFFC1F) == 0xD63F0000:
            raise Stop("indirect call at %x" % pc)
        elif (w & 0xFFFFF01F) == 0xD503201F:  # NOP / hints
            pass
        elif (w & 0xFFE0001F) == 0xD4200000:
            raise Stop("BRK at %x" % pc)
        elif (w & 0x3A000000) == 0x28000000:  # LDP/STP
            opc, vec, load, mode = w >> 30, (w >> 26) & 1, (w >> 22) & 1, (w >> 23) & 3
            size = (4 << opc) if vec else (8 if opc & 2 else 4)
            imm = sx((w >> 15) & 0x7F, 7) * size
            rt2 = (w >> 10) & 31
            base = s.r(rn, sp=True)
            a = base if mode == 1 else base + imm
            for k, rt in enumerate((rd, rt2)):
                ad = a + k * size
                if load:
                    val = s.load(ad, size)
                    if vec:
                        s.v[rt] = val
                    else:
                        s.w(rt, val)
                else:
                    s.store(ad, size, s.v[rt] if vec else s.r(rt))
            if mode in (1, 3):
                s.w(rn, base + imm, sp=True)
        elif (w & 0x3B000000) == 0x39000000 or (w & 0x3B200000) == 0x38000000 or (w & 0x3B200C00) == 0x38200800:
            size, vec, opc = w >> 30, (w >> 26) & 1, (w >> 22) & 3  # LDR/STR (immediate, register, pre/post)
            nbytes = 16 if (vec and opc & 2) else 1 << size
            base = s.r(rn, sp=True)
            wb = None
            if (w & 0x3B000000) == 0x39000000:
                a = base + ((w >> 10) & 0xFFF) * nbytes
            elif (w & 0x3B200C00) == 0x38200800:
                opt, scaled, v = (w >> 13) & 7, (w >> 12) & 1, s.r(rm)
                v = {2: v & 0xFFFFFFFF, 3: v, 6: sx(v, 32), 7: v}.get(opt, v)
                a = base + (v << ((nbytes.bit_length() - 1) if scaled else 0))
            else:
                imm, m = sx((w >> 12) & 0x1FF, 9), (w >> 10) & 3
                a = base + imm if m in (0, 3) else base
                if m in (1, 3):
                    wb = base + imm
            if vec:
                if opc & 1:
                    s.v[rd] = s.load(a, nbytes)
                else:
                    s.store(a, nbytes, s.v[rd])
            elif opc == 0:
                s.store(a, nbytes, s.r(rd))
            elif opc == 1:
                s.w(rd, s.load(a, nbytes))
            else:
                s.w(rd, sx(s.load(a, nbytes), 8 * nbytes) & (0xFFFFFFFF if opc == 3 else M64))
            if wb is not None:
                s.w(rn, wb, sp=True)
        elif (w & 0x3B000000) == 0x18000000:  # LDR (literal)
            a = pc + 4 * sx((w >> 5) & 0x7FFFF, 19)
            opc = w >> 30
            if (w >> 26) & 1:
                s.v[rd] = s.load(a, [4, 8, 16][opc])
            else:
                s.w(rd, s.load(a, 8 if opc else 4))
        elif (w & 0xFFE01FE0) == 0x1E601000:  # FMOV d, #imm
            s.v[rd] = vfp8((w >> 13) & 0xFF)
        elif (w & 0xFFFFFC00) == 0x9E670000:  # FMOV d, x
            s.v[rd] = s.r(rn)
        elif (w & 0xFFFFFC00) == 0x9E660000:  # FMOV x, d
            s.w(rd, s.v[rn] & M64)
        elif (w & 0xFFFFFC00) == 0x1E604000:  # FMOV d, d
            s.v[rd] = s.v[rn] & M64
        elif (w & 0xFFE0FC00) in (0x1E602800, 0x1E603800, 0x1E600800, 0x1E601800):  # FADD/FSUB/FMUL/FDIV
            a, b = b2d(s.v[rn]), b2d(s.v[rm])
            op = (w >> 12) & 0xF
            s.v[rd] = d2b({2: a + b, 3: a - b, 0: a * b, 1: (a / b if b else float("inf"))}[op])
        elif (w & 0xFFFFFC00) == 0x1E614000:  # FNEG
            s.v[rd] = d2b(-b2d(s.v[rn]))
        elif (w & 0xFFFFFC00) == 0x1E60C000:  # FABS
            s.v[rd] = d2b(abs(b2d(s.v[rn])))
        elif (w & 0xFFE0FC07) == 0x1E602000:  # FCMP d, d / #0
            a = b2d(s.v[rn])
            b = 0.0 if (w >> 3) & 1 else b2d(s.v[rm])
            s.flags = (0, 1, 1, 0) if a == b else ((1, 0, 0, 0) if a < b else (0, 0, 1, 0))
        elif (w & 0xFFE00C10) == 0x1E600400:  # FCCMP d, d
            if s.cond((w >> 12) & 15):
                a, b = b2d(s.v[rn]), b2d(s.v[rm])
                s.flags = (0, 1, 1, 0) if a == b else ((1, 0, 0, 0) if a < b else (0, 0, 1, 0))
            else:
                f = w & 15
                s.flags = (f >> 3 & 1, f >> 2 & 1, f >> 1 & 1, f & 1)
        elif (w & 0xFFE00C00) == 0x1E600C00:  # FCSEL
            s.v[rd] = s.v[rn] if s.cond((w >> 12) & 15) else s.v[rm]
        elif (w & 0x7FFFFC00) == 0x1E790000:  # FCVTZU
            f = b2d(s.v[rn])
            s.w(rd, max(0, min(int(f), mask)) if f == f and abs(f) != float("inf") else 0)
        elif (w & 0x7FFFFC00) == 0x1E780000:  # FCVTZS
            f = b2d(s.v[rn])
            s.w(rd, (int(f) if f == f and abs(f) != float("inf") else 0) & mask)
        elif (w & 0x7FFFFC00) == 0x1E630000:  # UCVTF d
            s.v[rd] = d2b(float(s.r(rn) & mask))
        elif (w & 0x7FFFFC00) == 0x1E620000:  # SCVTF d
            s.v[rd] = d2b(float(sx(s.r(rn), bits)))
        elif (w & 0x9FF80400) == 0x0F000400 or (w & 0xFFF8FC00) in (0x2F00E400, 0x6F00E400):  # MOVI
            if ((w >> 16) & 7) << 5 | (w >> 5) & 31:
                raise Stop("MOVI at %x" % pc)
            s.v[rd] = 0
        else:
            raise Stop("instruction %08x at %x" % (w, pc))
        s.pc = nxt


def crypt_key(img):
    """The address of CryptString's key table: the first ADRP in the function and the ADD (or LDR) that completes it
    with the same register, or None when CryptString isn't there or isn't that shape. Read once per image."""
    if hasattr(img, "_crypt_key"):
        return img._crypt_key
    key = None
    ca = img.sym.get(SYM_CRYPT)
    if ca:
        end = min(img.end_of(ca), ca + 0x400)
        for k in range(ca, end - 4, 4):
            w = img.word(k)
            if (w & 0x9F000000) != 0x90000000:  # ADRP
                continue
            reg, page = w & 31, (k & ~0xFFF) + (adr_imm(w) << 12)
            for j in range(k + 4, min(end, k + 0x40), 4):
                w2 = img.word(j)
                if (w2 & 0xFFC00000) == 0x91000000 and (w2 >> 5) & 31 == reg:  # ADD Xd, Xreg, #imm
                    key = page + ((w2 >> 10) & 0xFFF)
                    break
            if key is not None:
                break
    img._crypt_key = key
    return key


def new_emu(img, exact=False):
    e = Emu(img, exact)
    e.crypt_key = crypt_key(img)
    return e


# ------------------------------------------------------------------------------------------------ the camera table
def set_model_info(img, model_id):
    """SetModelInfo for one camera: (name, exposure, noise, sharpness), or None when the converter refuses the id."""
    e = new_emu(img)
    e.x[0], e.x[1], e.x[2] = e.HOST, e.NEG, model_id
    try:
        e.run(img.need(SYM_SET), maxsteps=20000)
    except Stop:
        return None
    name = e.strings.get(e.NEG + NEG_UNIQUE, "").strip()
    if not name or NEG_EXPOSURE not in e.fields:
        return None
    return name, e.fields.get(NEG_EXPOSURE), e.fields.get(NEG_NOISE), e.fields.get(NEG_SHARPNESS)


def find_model_id(img, make, model):
    e = new_emu(img)
    e.strings[e.EXIF + 0x18] = make
    e.strings[e.EXIF + 0x28] = model
    e.x[0], e.x[1] = e.EXIF, e.SHARED
    try:
        e.run(img.need(SYM_FIND), maxsteps=50000)
    except Stop:
        return None
    return e.x[0] & 0xFFFFFFFF


def cameras(img):
    """Every camera id SetModelInfo answers, from 0 until 64 ids in a row are refused."""
    out, misses, i = {}, 0, 0
    while misses < 64 and i < 8192:
        got = set_model_info(img, i)
        if got:
            out[i] = got
            misses = 0
        else:
            misses += 1
        i += 1
    return out


def name_tests(img):
    """(id, kind, string) for each name test in FindModelID that returns a camera id: the string the test compares
    against (an ADRP + ADD into x1), the test (Matches / StartsWith), then the id moved into w0."""
    start = img.need(SYM_FIND)
    end = img.end_of(start)
    tests = {img.sym[n]: k for n, k in NAME_TESTS.items() if n in img.sym}
    page, cur, pending, out = None, None, None, []
    for pc in range(start, end, 4):
        w = img.word(pc)
        if (w & 0x9F00001F) == 0x90000001:  # ADRP x1
            page = (pc & ~0xFFF) + (adr_imm(w) << 12)
            continue
        if (w & 0xFFC003FF) == 0x91000021 and page is not None:  # ADD x1, x1, #imm
            a = page + ((w >> 10) & 0xFFF)
            raw = img.read(a, 256) or b""
            cur = raw.split(b"\0", 1)[0].decode("latin1")
            continue
        t = bl_target(pc, w)
        if t is not None:
            pending = (tests[t], cur) if t in tests and cur else None
            continue
        if pending and (w & 0xFFE0001F) == 0x52800000:  # MOVZ w0, #imm
            out.append(((w >> 5) & 0xFFFF, pending[0], pending[1]))
            pending = None
        elif pending and (w & 0xFF8003FF) == 0x320003E0:  # ORR w0, wzr, #bitmask
            out.append((bitmask(0, (w >> 10) & 0x3F, (w >> 16) & 0x3F, 32), pending[0], pending[1]))
            pending = None
    return out


def verified_names(img, cams, tests):
    """The name tests that FindModelID itself answers with their camera id, as {id: [{make, model, prefix}]}."""
    out = {}
    for cid, kind, s in tests:
        if cid not in cams:
            continue
        brand = cams[cid][0].split()[0]
        makes = MAKES.get(brand, []) + [brand, brand.upper()]
        for make in dict.fromkeys(makes):
            if find_model_id(img, make, s) == cid:
                entry = {"make": make, "model": s}
                if kind == "starts":
                    entry["prefix"] = True
                if entry not in out.setdefault(cid, []):
                    out[cid].append(entry)
                break
    return out


def fujifilm_rule(img, cams):
    """ReadFuji's bias rule: BaselineExposure += offset - RawExposureBias for the bodies its model test lets through.
    Returns (offset, {ids}) or raises Stop when the code is not the shape this reads."""
    f = img.need(SYM_FUJI)
    end = img.end_of(f)
    get, setr = img.need(SYM_SR_GET), img.need(SYM_SR_SET)
    site = None
    for pc in range(f, end - 8, 4):
        w, w1, w2 = img.word(pc), img.word(pc + 4), img.word(pc + 8)
        # BL As_real64 (the bias); FMOV dA, #k; FSUB dB, dA, d0
        if bl_target(pc, w) == get and (w1 & 0xFFE01FE0) == 0x1E601000 and (w2 & 0xFFE0FC00) == 0x1E603800 \
                and (w2 >> 5) & 31 == w1 & 31 and (w2 >> 16) & 31 == 0:
            site = pc
            break
    if site is None:
        raise Stop("ReadFuji: no bias rule")
    # the block starts where the model test branches to, just before the bias is read
    targets = {}
    for pc in range(max(f, site - 0x800), site, 4):
        t = cond_target(pc, img.word(pc))
        if t is not None and site - 0x30 <= t <= site:
            targets.setdefault(t, []).append(pc)
    if not targets:
        raise Stop("ReadFuji: no model test before the bias rule")
    block = min(targets)
    # the model test: from the stack slot that holds cr_shared, through its model id, to the block (or away)
    last = max(targets[block])
    gate = None
    for pc in range(last, max(f, last - 0x80), -4):
        ld = ldr_imm(img.word(pc), 4)
        if ld and ld[2] == MODEL_OFF:
            prev = ldr_imm(img.word(pc - 4), 8)
            if prev and prev[1] == 31 and prev[0] == ld[1]:
                gate = (pc - 4, prev[2])
            break
    if gate is None:
        raise Stop("ReadFuji: model test not found")
    ids = set()
    for cid, (name, *_rest) in cams.items():
        if not name.startswith("Fujifilm"):
            continue
        e = new_emu(img)
        e.store(e.sp + gate[1], 8, e.SHARED)
        e.store(e.SHARED + MODEL_OFF, 4, cid)
        try:
            at = e.run(gate[0], stop=block, maxsteps=400, within=(gate[0], block + 4))
        except Stop:
            continue
        if at == block:
            ids.add(cid)
    # the rule itself, run from the block to the store of the new BaselineExposure, at two biases
    store = next((pc for pc in range(site, min(end, site + 0x100), 4) if bl_target(pc, img.word(pc)) == setr), None)
    neg = None
    for pc in range(site, store or site, 4):
        w = img.word(pc)
        if (w & 0xFFC0001F) == 0x91000000 and (w >> 10) & 0xFFF == NEG_EXPOSURE:  # ADD x0, xN, #BaselineExposure
            neg = (w >> 5) & 31
            break
    if store is None or neg is None:
        raise Stop("ReadFuji: bias rule store not found")

    def run_rule(bias):
        e = new_emu(img, exact=True)
        # cr_shared / cr_info read as non-zero (the bias is recorded) and not equal to any small flag value
        e.fill = (e.SHARED, e.SHARED + 0x4000, 1)
        for k in range(0, 0x400, 8):
            e.store(e.sp + k, 8, e.SHARED)
        e.x[neg] = e.NEG
        e.fields[NEG_EXPOSURE] = 0.0
        e.iso = 400
        orig = e.call

        def call(tgt, ret, orig=orig, e=e):
            if tgt == get and not (e.NEG <= e.x[0] < e.NEG + 0x10000):
                e.v[0] = d2b(bias)
                e.pc = ret
            else:
                orig(tgt, ret)

        e.call = call
        e.run(block, stop=store + 4, maxsteps=400, within=(block, store + 8))
        return e.fields.get(NEG_EXPOSURE)

    r0, r1 = run_rule(0.0), run_rule(1.0)
    if r0 is None or r1 is None or abs((r1 - r0) + 1.0) > 1e-9:
        raise Stop("ReadFuji: bias rule is not offset - bias")
    return round(r0, 6), ids


def canon_regions(img):
    """ReadCanonCR3's ISO step (from the ISOSpeedRating call to where the step joins) and its white-level adjustment
    (from its model test to the join after AdjustBaselineExposureForWhiteLevels): ((start, stop, shared reg), ...)."""
    f = img.need(SYM_CR3)
    end = img.end_of(f)
    iso_fn, adj = img.need(SYM_ISO), img.need(SYM_WHITE)
    words = [(pc, img.word(pc)) for pc in range(f, end, 4)]

    def bhi(pc, w):
        return pc + 4 * sx((w >> 5) & 0x7FFFF, 19) if (w & 0xFF00001F) == 0x54000008 else None

    iso_r = white_r = None
    for i, (pc, w) in enumerate(words):
        t = bl_target(pc, w)
        if t == iso_fn and iso_r is None:
            for j in range(i + 1, min(i + 4, len(words))):
                ld = ldr_imm(words[j][1], 4)
                if ld and ld[2] == MODEL_OFF:
                    for k in range(j + 1, min(j + 5, len(words))):
                        tt = bhi(*words[k])
                        if tt:
                            iso_r = (words[i + 1][0], tt, ld[1])
                            break
                    break
        if t == adj and white_r is None and i + 1 < len(words):
            pc2, w2 = words[i + 1]
            join = pc2 + 4 * sx(w2 & 0x3FFFFFF, 26)
            for j in range(i, 0, -1):
                ld = ldr_imm(words[j][1], 4)
                if ld and ld[2] == MODEL_OFF and any(bhi(*words[k]) for k in range(j + 1, min(j + 5, len(words)))):
                    white_r = (words[j][0], join, ld[1])
                    break
    if not iso_r or not white_r:
        raise Stop("ReadCanonCR3: ISO or white-level rule not found")
    return iso_r, white_r, adj


def canon_negative_reg(img, region):
    """The register ReadCanonCR3 keeps cr_negative in: the base of the `add x0, xN, #BaselineExposure` in the region."""
    for pc in range(region[0], region[1], 4):
        w = img.word(pc)
        if (w & 0xFFC0001F) == 0x91000000 and (w >> 10) & 0xFFF == NEG_EXPOSURE:
            return (w >> 5) & 31
    return 28


def run_region(img, e, region, adj=None):
    start, stop, reg = region
    e.x[reg] = e.SHARED
    if adj:
        e.inline = {adj}
    e.run(start, stop=stop, maxsteps=20000)


def canon_rule(img, cid, regions):
    """{"iso": [[from ISO, EV], ...], "nominal_white": N or None} for one Canon body."""
    iso_r, white_r, adj = regions
    neg_iso, neg_white = canon_negative_reg(img, iso_r), canon_negative_reg(img, white_r)
    steps = []
    for iso in CANON_ISOS:
        e = new_emu(img)
        e.store(e.SHARED + MODEL_OFF, 4, cid)
        e.x[neg_iso] = e.NEG
        e.fields[NEG_EXPOSURE] = 0.0
        e.iso = iso
        e.x[0] = iso
        run_region(img, e, iso_r)
        ev = round(e.fields.get(NEG_EXPOSURE, 0.0), 4)
        if not steps or steps[-1][1] != ev:
            steps.append([iso, ev])

    def white_delta(spec, black):
        e = new_emu(img, exact=True)
        e.store(e.SHARED + MODEL_OFF, 4, cid)
        e.store(e.SHARED + 0xE70, 1, 0)
        e.store(e.SHARED + 0xDA8, 4, spec)
        for i in range(4):
            e.store(e.SHARED + 0xD40 + 8 * i, 8, d2b(float(black)))
        e.x[neg_white] = e.NEG
        e.fields[NEG_EXPOSURE] = 0.0
        run_region(img, e, white_r, adj)
        return e.fields.get(NEG_EXPOSURE, 0.0)

    nominal = None
    d1, d2 = white_delta(9000, 512), white_delta(11000, 1024)
    if d1 < -1e-6 and d2 < -1e-6:
        n1, n2 = 512 + (9000 - 512) / 2 ** d1, 1024 + (11000 - 1024) / 2 ** d2
        if abs(n1 - n2) < 0.5:
            nominal = int(round(n1))
    return {"iso": steps if any(ev != 0 for _, ev in steps) else [], "nominal_white": nominal}


# ------------------------------------------------------------------------------------------------ main
def app_version(app):
    try:
        with open(os.path.join(app, "Contents", "Info.plist"), "rb") as f:
            import plistlib
            return plistlib.load(f).get("CFBundleShortVersionString")
    except Exception:
        return None


def build(app, log):
    binary = os.path.join(app, "Contents", "MacOS", "Adobe DNG Converter")
    if not os.path.isfile(binary):
        raise Stop("Adobe DNG Converter not found at " + app)
    t0 = time.time()
    img = Image(binary)
    cams = cameras(img)
    if len(cams) < 100:
        raise Stop("only %d cameras read: this converter's code is not the shape this tool reads" % len(cams))
    log("%d cameras" % len(cams))
    notes = []
    try:
        names = verified_names(img, cams, name_tests(img))
        log("%d cameras with Exif name tests" % len(names))
    except Exception as ex:  # an optional rule: a note, not a failed read
        names = {}
        notes.append(str(ex))
    try:
        fuji_offset, fuji_ids = fujifilm_rule(img, cams)
        log("Fujifilm bias rule: offset %g, %d bodies" % (fuji_offset, len(fuji_ids)))
    except Exception as ex:  # an optional rule: a note, not a failed read
        fuji_offset, fuji_ids = None, set()
        notes.append(str(ex))
    canon = {}
    try:
        regions = canon_regions(img)
        for cid, (name, *_r) in cams.items():
            if name.startswith("Canon"):
                try:
                    rule = canon_rule(img, cid, regions)
                except Exception:
                    rule = None
                if rule:
                    canon[cid] = rule
        log("Canon CR3 rules: %d bodies" % len(canon))
    except Exception as ex:  # an optional rule: a note, not a failed read
        notes.append(str(ex))
    out = []
    for cid in sorted(cams):
        name, exposure, noise, sharpness = cams[cid]
        c = {"id": cid, "name": name, "baseline_exposure": round(exposure, 6)}
        if noise is not None:
            c["baseline_noise"] = round(noise, 6)
        if sharpness is not None:
            c["baseline_sharpness"] = round(sharpness, 6)
        if cid in names:
            c["exif"] = names[cid]
        if cid in fuji_ids:
            c["fujifilm_bias"] = {"offset": fuji_offset}
        if cid in canon:
            c["canon_cr3"] = canon[cid]
        out.append(c)
    st = os.stat(binary)
    return {
        "format": FORMAT,
        "version": VERSION,
        "source": {"app": app, "app_version": app_version(app), "binary_size": st.st_size, "binary_mtime": int(st.st_mtime)},
        "written": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "seconds": round(time.time() - t0, 2),
        "notes": notes,
        "cameras": out,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--app", default=DEFAULT_APP, help="the Adobe DNG Converter application (default: %(default)s)")
    ap.add_argument("-o", "--output", default=DEFAULT_OUT, help="where to write the table (default: %(default)s)")
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args()
    log = (lambda m: None) if a.quiet else (lambda m: print(m, file=sys.stderr))
    try:
        table = build(a.app, log)
    except (Stop, OSError, struct.error, ValueError, KeyError, IndexError) as ex:
        print("classic-adobe-cameras: %s" % ex, file=sys.stderr)
        return 1
    except Exception as ex:  # a converter this tool doesn't know the shape of: the details, then one readable line
        import traceback
        traceback.print_exc(file=sys.stderr)
        print("classic-adobe-cameras: this version of Adobe DNG Converter (%s) isn't one this tool can read yet (%s: %s)"
              % (app_version(a.app) or "unknown version", type(ex).__name__, ex), file=sys.stderr)
        return 1
    out = os.path.expanduser(a.output)
    os.makedirs(os.path.dirname(out) or ".", exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=".adobe-cameras.", dir=os.path.dirname(out) or ".")
    with os.fdopen(fd, "w") as f:
        json.dump(table, f, indent=1)
        f.write("\n")
    os.replace(tmp, out)
    log("wrote %s (%d cameras)" % (out, len(table["cameras"])))
    return 0


if __name__ == "__main__":
    sys.exit(main())
