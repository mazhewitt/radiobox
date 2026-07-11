import sys, json, glob, os
from datetime import datetime, timedelta

SP = os.path.dirname(os.path.abspath(__file__))
def parse_ts(s):
    # e.g. 2026-07-10T04:51:20.244526210Z — trim nanos to micros
    s = s.rstrip('Z')
    head, _, frac = s.partition('.')
    return datetime.fromisoformat(head + ('.' + frac[:6] if frac else ''))

wakes = {}          # turn_id -> dict
dispatches = []     # list of ts
seen = set()
for f in glob.glob(SP + '/spans/date=*/spans.ndjson'):
    for line in open(f):
        try: r = json.loads(line)
        except: continue
        key = (r.get('ts'), r.get('stage'), r.get('turn_id'))
        if key in seen: continue
        seen.add(key)
        st = r.get('stage'); a = r.get('attrs') or {}
        ts = parse_ts(r['ts']) if r.get('ts') else None
        if st == 'wake.capture' and a.get('wake_confidence') is not None:
            tid = r.get('turn_id')
            w = wakes.setdefault(tid, {'ts': ts, 'conf': a['wake_confidence'],
                                       'speech': False})
            if a.get('vad_endpointed') or (a.get('vad_speech_ms') or 0) > 0:
                w['speech'] = True
        elif st == 'wake.capture_after_boop':
            tid = r.get('turn_id')
            if tid in wakes and (a.get('vad_endpointed') or (a.get('vad_speech_ms') or 0) > 0):
                wakes[tid]['speech'] = True
        elif st in ('wake.dispatch', 'follow_up.capture') and ts:
            dispatches.append(ts)

dispatches.sort()
events = sorted(wakes.values(), key=lambda w: w['ts'])
W = timedelta(seconds=20)

for i, w in enumerate(events):
    fu = w['speech']
    if not fu:  # dispatch shortly after wake = command was sent
        fu = any(w['ts'] <= d <= w['ts'] + W for d in dispatches)
    if not fu:  # retry: another wake within 20s after this one
        fu = any(0 < (e['ts'] - w['ts']).total_seconds() <= 20 for e in events[i+1:i+5])
    w['true_act'] = fu

n = len(events)
true_n = sum(w['true_act'] for w in events)
print(f"wakes={n} true={true_n} false={n-true_n} ({100*(n-true_n)/n:.0f}% false)")

# distribution by class
import statistics
tc = sorted(w['conf'] for w in events if w['true_act'])
fc = sorted(w['conf'] for w in events if not w['true_act'])
def q(xs, p): return xs[min(len(xs)-1, int(p*len(xs)))]
print(f"true : n={len(tc)} min={tc[0]:.3f} p10={q(tc,.1):.3f} p25={q(tc,.25):.3f} med={q(tc,.5):.3f} max={tc[-1]:.3f}")
print(f"false: n={len(fc)} min={fc[0]:.3f} p25={q(fc,.25):.3f} med={q(fc,.5):.3f} p75={q(fc,.75):.3f} p90={q(fc,.9):.3f} max={fc[-1]:.3f}")

print()
print("thr    kept_true  lost_true  false_pass  false_blocked  false/day")
days = (events[-1]['ts'] - events[0]['ts']).total_seconds() / 86400
for thr in [0.72,0.74,0.76,0.78,0.80,0.82,0.84,0.86,0.88,0.90,0.92,0.94]:
    kt = sum(1 for w in events if w['true_act'] and w['conf'] >= thr)
    lt = len(tc) - kt
    fp = sum(1 for w in events if not w['true_act'] and w['conf'] >= thr)
    fb = len(fc) - fp
    print(f"{thr:.2f}   {kt:4d} ({100*kt/len(tc):5.1f}%)  {lt:3d}   {fp:4d} ({100*fp/len(fc):5.1f}%)   {fb:4d}      {fp/days:.1f}")
