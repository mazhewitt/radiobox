#!/usr/bin/env python3
"""Partition the gaps in TEST-GAPS.md into lanes for .claude/workflows/test-gap-lanes.js.

usage: make_lanes.py <repo> <major|minor|all> <K lanes> <lane-root> <unit-id-prefix> [--max-units N]

A unit is up to 6 gaps of one capability that go in one test file. Every named
test file belongs to exactly one lane, so lanes never edit the same file. Within
a lane, units holding major gaps come first; --max-units keeps the first N units
of each lane (the rest stay in TEST-GAPS.md for the next run). Lanes JSON goes
to stdout, a summary to stderr. A helper with no tests, like its neighbours.
"""
import re, os, sys, json, glob, collections
repo, filt, K, root, prefix = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4], sys.argv[5]
bycap = False
MAXU = int(sys.argv[sys.argv.index('--max-units') + 1]) if '--max-units' in sys.argv else 10 ** 6
sev = {}
CAP = 6
gaps = []; cur = None; item = None
for l in open(f'{repo}/.scratch/spec-traceability/TEST-GAPS.md'):
    m = re.match(r'## (\S+) \((\d+) gaps', l)
    if m: cur = m.group(1); continue
    m = re.match(r'- \*\*(major|minor)\*\* `([^`]+)`', l)
    if m and cur: item = {'cap': cur, 'sev': m.group(1), 'id': m.group(2), 'file': ''}; gaps.append(item); sev[item['id']] = item['sev']; continue
    if item and 'Test goes in:' in l:
        f = l.split('Test goes in:')[1].strip(); item['file'] = re.split(r'[ ,(;]', f)[0].strip('`').rstrip(':').rstrip('/')
tick = {}
for f in sorted(glob.glob(f'{repo}/.scratch/spec-trace-followups/*test-gaps.md')):
    t = open(f).read()
    for c in {g['cap'] for g in gaps}:
        if re.search(r'`' + re.escape(c) + r'`', t) or t.startswith('# ' + c + ':'): tick.setdefault(c, os.path.basename(f))
sel = [g for g in gaps if filt == 'all' or g['sev'] == filt]
def key(g):
    f = g['file']; b = os.path.basename(f)
    if re.search(r'\.(rs|ts|py|sh|js|yml|bats)$', b): return ('file', b)          # a named file: shared across capabilities
    return ('dir', f or '?', g['cap'])                                             # a directory: a new file per capability
groups = collections.OrderedDict()
for g in sel: groups.setdefault((g['cap'], key(g)), []).append(g)
# union-find over groups: same named file -> same lane; optionally same capability -> same lane
parent = {}
def find(x):
    parent.setdefault(x, x)
    while parent[x] != x: parent[x] = parent[parent[x]]; x = parent[x]
    return x
def union(a, b): parent[find(a)] = find(b)
for (cap, k) in groups:
    find((cap, k))
    if k[0] == 'file': union((cap, k), ('F', k[1]))
    if bycap: union((cap, k), ('C', cap))
comps = collections.defaultdict(list)
for gk in groups: comps[find(gk)].append(gk)
sized = sorted(comps.values(), key=lambda c: -sum(len(groups[g]) for g in c))
lanes = [[] for _ in range(K)]; load = [0] * K
for c in sized:
    i = load.index(min(load)); lanes[i].extend(c); load[i] += sum(len(groups[g]) for g in c)
out = []; n = 0
for i, lane in enumerate(lanes):
    units = []
    for gk in sorted(lane, key=lambda g: (g[0], str(g[1]))):
        ids = [g['id'] for g in groups[gk]]
        for j in range(0, len(ids), CAP):
            units.append({'ticket': tick[gk[0]], 'capability': gk[0], 'scenarios': ids[j:j + CAP]})
    units.sort(key=lambda u: -sum(sev[x] == 'major' for x in u['scenarios']))   # stable: major-bearing units first
    units = units[:MAXU]
    for u in units:
        n += 1; u['id'] = f'{prefix}{n:03d}'
    out.append({'name': f'lane{i + 1}', 'dir': f'{root}/lane{i + 1}', 'units': [{'id': u['id'], **{k: v for k, v in u.items() if k != 'id'}} for u in units]})
json.dump(out, sys.stdout, indent=1)
picked = [x for l in out for u in l['units'] for x in u['scenarios']]
sys.stderr.write(f"picked {len(picked)} gaps ({sum(sev[x] == 'major' for x in picked)} major) in {sum(len(l['units']) for l in out)} units\n")
sys.stderr.write(f"gaps {len(sel)} groups {len(groups)} comps {len(comps)} biggest {[sum(len(groups[g]) for g in c) for c in sized[:5]]} lane loads {load} units {[len(l['units']) for l in out]}\n")
