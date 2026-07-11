#!/usr/bin/env python3
"""Analyze an A10 wake-clipping probe capture.

Usage: analyze_probe.py cap.wav markers.txt

The probe plays tone A (3s 1kHz) then tone B 1.5s later while recording
kitchen_mic. If the amp was awake, both tones' acoustic onsets match their
wall-clock play marks (delta_capture == delta_wallclock) and tone A is
full-length. If the amp was asleep, tone A's onset is late and/or its head
is missing; tone B is the awake control.
"""
import sys, wave, struct, math

def goertzel(x, r, f):
    k = 2 * math.pi * f / r
    c = 2 * math.cos(k)
    s1 = s2 = 0.0
    for v in x:
        s0 = v + c * s1 - s2
        s2 = s1
        s1 = s0
    return math.sqrt(max(s1 * s1 + s2 * s2 - c * s1 * s2, 0)) / len(x)

def segments(pw, th, min_windows=3):
    segs, cur = [], None
    for i, p in enumerate(pw):
        if p > th and cur is None:
            cur = i
        elif p <= th and cur is not None:
            if i - cur >= min_windows:
                segs.append((cur * 0.02, i * 0.02))
            cur = None
    if cur is not None:
        segs.append((cur * 0.02, len(pw) * 0.02))
    return segs

capf, markf = sys.argv[1], sys.argv[2]
marks = {}
for line in open(markf):
    parts = line.split()
    if len(parts) == 2 and parts[0].startswith("play"):
        marks[parts[0]] = float(parts[1])
wall_delta = marks["playB_start"] - marks["playA_start"]

w = wave.open(capf, "rb")
n, ch, r = w.getnframes(), w.getnchannels(), w.getframerate()
raw = w.readframes(n)
w.close()
samples = struct.unpack(f"<{n*ch}h", raw)
print(f"capture {n/r:.2f}s {ch}ch {r}Hz; wall-clock A->B delta {wall_delta:.2f}s")

for c in range(ch):
    mono = [samples[i * ch + c] for i in range(n)]
    win = int(r * 0.02)
    pw = [goertzel(mono[i:i + win], r, 1000) for i in range(0, n - win, win)]
    mx = max(pw)
    for name, th in (("strong", mx * 0.25), ("low", 15)):
        segs = segments(pw, th)
        print(f"ch{c} {name}(>{th:.0f}): " + ", ".join(f"{a:.2f}-{b:.2f}" for a, b in segs))
    print(f"ch{c} peak={mx:.0f}")
    # tone A expected ~1.0s in (probe sleeps 1.0 before playA)
    segs = segments(pw, 15)
    a = [s for s in segs if s[0] < marks_a_end] if (marks_a_end := 1.0 + 3.5) else segs
    b = [s for s in segs if s[0] >= marks_a_end]
    if a and b:
        cap_delta = b[0][0] - a[0][0]
        print(f"ch{c} onsetA={a[0][0]:.2f}s lenA={a[-1][1]-a[0][0]:.2f}s "
              f"onsetB={b[0][0]:.2f}s cap_delta={cap_delta:.2f}s "
              f"wake_latency≈{wall_delta - cap_delta:+.2f}s")
    elif b and not a:
        print(f"ch{c} TONE A MISSING ENTIRELY — amp asleep through tone A; onsetB={b[0][0]:.2f}s")
