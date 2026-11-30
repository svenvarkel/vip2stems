#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = ["numpy", "soundfile"]
# ///
"""Render Samplitude 8 .VIP edits to per-track stem WAVs (no plugins, no faders).

Reverse-engineered objc layout (int32 LE, samples):
  @0 phys file index, @8/@12 source start/end, @16/@24 timeline start/end,
  @72/@80 fade-in/out length, @88 object gain (65535 = 1.0), @48 flags (0x80 = muted).
Object AUFX param '\\x01' = pitch shift in semitones (float).

Usage:  ./vip2stems.py PROJECT.VIP --list
        ./vip2stems.py PROJECT.VIP OUTDIR
"""
import argparse, os, re, struct, subprocess, sys, tempfile
import numpy as np
import soundfile as sf

SR = 44100


def chunks(d, o, end):
    while o + 8 <= end:
        cid = d[o:o + 4]; sz = struct.unpack_from('<I', d, o + 4)[0]
        yield cid, o + 8, sz
        o += 8 + sz + (sz & 1)


def cstr(b):
    return b.split(b'\0')[0].decode('cp1257', 'replace')


def pitch_of(blob):
    """Semitone shift from object AUFX: AFXP named '\\x01', float at body+36."""
    for m in re.finditer(rb'AFXP', blob):
        body = blob[m.start() + 8:m.start() + 52]
        if body[0:2] == b'\x01\0':
            return struct.unpack_from('<f', body, 36)[0]
    return 0.0


def parse(path):
    d = open(path, 'rb').read()
    assert d[:4] == b'RIFF' and d[8:12] == b'SEKD', 'not a Samplitude VIP'
    phys, tracks = [], []
    for cid, b, sz in chunks(d, 12, len(d)):
        if cid == b'LIST' and d[b:b + 4] == b'phys':
            phys = [cstr(d[b2 + 260:b2 + 520]) for _, b2, _ in chunks(d, b + 4, b + sz)]
        if cid == b'LIST' and d[b:b + 4] == b'trks':
            for ti, (_, b2, s2) in enumerate(chunks(d, b + 4, b + sz)):
                tr = {'idx': ti, 'name': '', 'objs': []}
                for c3, b3, s3 in chunks(d, b2 + 4, b2 + s2):
                    if c3 == b'trci':
                        tr['name'] = cstr(d[b3 + 44:b3 + 88])
                    if c3 == b'LIST' and d[b3:b3 + 4] == b'objs':
                        for c4, b4, s4 in chunks(d, b3 + 4, b3 + s3):
                            if c4 == b'objc':
                                i = lambda o: struct.unpack_from('<i', d, b4 + o)[0]
                                tr['objs'].append(dict(
                                    file=phys[i(0)], src0=i(8), src1=i(12), tl0=i(16), tl1=i(24),
                                    fin=i(72), fout=i(80), gain=i(88) / 65535, flags=i(48),
                                    name=cstr(d[b4 + 204:b4 + 290]), pitch=0.0))
                            elif c4 == b'LIST' and tr['objs']:
                                tr['objs'][-1]['pitch'] = pitch_of(d[b4:b4 + s4])
                tracks.append(tr)
    return tracks


def resolve(winpath, root):
    """Map H:\\...\\x.WAV to a local file by basename (case-insensitive), searching root recursively."""
    base = winpath.split('\\')[-1].lower()
    for dp, _, fn in os.walk(root):
        for f in fn:
            if f.lower() == base:
                return os.path.join(dp, f)
    raise FileNotFoundError(winpath)


def pitch_shift(x, semis):
    # shortcut: needs the rubberband CLI (brew install rubberband); keeps length.
    with tempfile.TemporaryDirectory() as t:
        a, b = os.path.join(t, 'a.wav'), os.path.join(t, 'b.wav')
        sf.write(a, x, SR, subtype='FLOAT')
        subprocess.run(['rubberband', '-q', '-p', str(semis), a, b], check=True)
        y, _ = sf.read(b, dtype='float32', always_2d=True)
    n = len(x)
    return y[:n] if len(y) >= n else np.pad(y, ((0, n - len(y)), (0, 0)))


def is_muted(o):
    # shortcut: 0x200180 objects proved muted against the reference mix; exact bit (0x80 vs 0x200000) unknown.
    return bool(o['flags'] & 0x80)


def resolve_overlaps(objs):
    """A later object covers an earlier one on the same track; only its fade-in length crossfades.
    Verified against the reference mix (sum and head-cut variants matched worse)."""
    objs = sorted((dict(o) for o in objs if not is_muted(o)), key=lambda o: o['tl0'])
    for a, b in zip(objs, objs[1:]):
        cut = b['tl0'] + max(b['fin'], 1)
        if a['tl1'] > cut and a['tl1'] - b['tl0'] > a['fout'] + 8:
            a['src1'] -= a['tl1'] - cut
            a['tl1'] = cut
            a['fout'] = cut - b['tl0']
    return objs


def render_track(tr, root):
    objs = resolve_overlaps(tr['objs'])
    end = max((o['tl1'] for o in objs), default=0)
    out = np.zeros((end, 2), dtype=np.float32)
    for o in objs:
        n = o['tl1'] - o['tl0']
        with sf.SoundFile(resolve(o['file'], root)) as f:
            f.seek(o['src0'])
            x = f.read(n, dtype='float32', always_2d=True)
        if x.shape[1] == 1:
            x = np.repeat(x, 2, axis=1)
        x = x[:, :2]
        if len(x) < n:
            x = np.pad(x, ((0, n - len(x)), (0, 0)))
        if o['pitch']:
            x = pitch_shift(x, o['pitch'])
        # shortcut: linear fades; Samplitude's default curve is unverified (fades are ~4 ms, inaudible).
        env = np.ones(n, dtype=np.float32)
        if o['fin']:
            k = min(o['fin'], n); env[:k] = np.linspace(0, 1, k, dtype=np.float32)
        if o['fout']:
            k = min(o['fout'], n); env[n - k:] *= np.linspace(1, 0, k, dtype=np.float32)
        out[o['tl0']:o['tl1']] += x * (env * o['gain'])[:, None]
    return out


def _selftest():
    o = lambda tl0, tl1, fin=176, fout=176, flags=0x100: dict(src0=0, src1=tl1 - tl0, tl0=tl0, tl1=tl1,
                                                              fin=fin, fout=fout, flags=flags)
    a, b = resolve_overlaps([o(1000, 5000), o(4000, 9000)])
    assert (a['tl1'], a['fout'], b['tl0']) == (4176, 176, 4000)
    a, b = resolve_overlaps([o(0, 1176), o(1000, 2000)])      # plain crossfade stays untouched
    assert a['tl1'] == 1176
    assert len(resolve_overlaps([o(0, 10, flags=0x200180), o(0, 10)])) == 1


def main():
    _selftest()
    ap = argparse.ArgumentParser()
    ap.add_argument('vip'); ap.add_argument('outdir', nargs='?')
    ap.add_argument('--list', action='store_true')
    a = ap.parse_args()
    root = os.path.dirname(os.path.abspath(a.vip))
    tracks = [t for t in parse(a.vip) if t['objs']]
    if a.list or not a.outdir:
        for t in tracks:
            print(f"{t['idx']:2d} {t['name']}")
            for o in sorted(t['objs'], key=lambda o: o['tl0']):
                print(f"    {o['tl0']/SR:8.3f}-{o['tl1']/SR:8.3f}s  src@{o['src0']/SR:8.3f}s  "
                      f"g={o['gain']:.3f} fl={o['flags']:#x} p={o['pitch']:+.0f} fi={o['fin']} fo={o['fout']}  {o['name']}"
                      f"{'  MUTED' if is_muted(o) else ''}")
        return
    os.makedirs(a.outdir, exist_ok=True)
    length = max(o['tl1'] for t in tracks for o in t['objs'])
    for t in tracks:
        if all(is_muted(o) for o in t['objs']):
            continue
        y = render_track(t, root)
        y = np.pad(y, ((0, length - len(y)), (0, 0)))  # all stems same length, start at 0
        fn = os.path.join(a.outdir, f"{t['idx']:02d}_{re.sub(r'[^\w-]', '_', t['name'])}.wav")
        sf.write(fn, y, SR, subtype='FLOAT')
        print(fn, f"peak={np.abs(y).max():.3f}", file=sys.stderr)


if __name__ == '__main__':
    main()
