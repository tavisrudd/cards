"""Generate C194 calendar mockups as Org files from real org-view card data.

Usage: python3 mockgen.py REPO OUTDIR
"""
import collections, datetime as dt, pathlib, re, subprocess, sys

REPO = pathlib.Path(sys.argv[1]).expanduser()
OUT = pathlib.Path(sys.argv[2])
HOME_REPO = '~/' + str(REPO.relative_to(pathlib.Path.home()))
TS = re.compile(r'\[(\d{4}-\d{2}-\d{2}) \w{3} (\d{2}:\d{2})\]')
CID = re.compile(r'\bC\d{1,4}\b')
SHADE = ' ░▒▓█'
TODAY = dt.date(2026, 10, 7)

titles, events = {}, []

for p in sorted(REPO.glob('notes/C*/*.org')):
    card = p.parent.name
    heading, inlb, cur = None, False, None
    for line in p.read_text(errors='replace').splitlines():
        if line.startswith('#+title:') and p.name == 'index.org':
            titles[card] = line.split('—', 1)[-1].strip()
        if line.startswith('*'):
            heading = re.sub(r'^\*+\s+(TODO|DONE|STARTED|NEXT|WAITING|CANCELLED)?\s*', '', line).strip()
        s = line.strip()
        if s == ':LOGBOOK:':
            inlb = True; continue
        if s == ':END:':
            inlb = False; cur = None; continue
        if not inlb:
            continue
        m = TS.search(s)
        if s.startswith('- ') and m:
            body = s[2:m.start()].strip()
            if body.startswith('Card state'):
                kind, what = 'card', body.replace('Card state ', '')
            elif body.startswith('State'):
                st = re.findall(r'"(\w+)"', body)
                kind, what = 'task', f'{st[1]} → {st[0]}' if len(st) == 2 else body
            else:
                kind, what = 'meta', body
            cur = dict(src='log', card=card, date=m[1], time=m[2], kind=kind, what=what,
                       heading=heading, file=p.name, session=None, who=None, note=None)
            events.append(cur)
        elif cur is not None:
            k, _, v = s.partition(':')
            if k == 'Session-ID': cur['session'] = v.strip()
            elif k in ('Agent', 'User'): cur['who'] = v.strip()
            elif k == 'Note': cur['note'] = v.strip()

log = subprocess.run(['git', '-C', str(REPO), 'log', '--date=format:%Y-%m-%d %H:%M',
                      '--pretty=%h\t%ad\t%s'], capture_output=True, text=True).stdout
for line in log.splitlines():
    sha, d, subj = line.split('\t', 2)
    ids = list(dict.fromkeys(CID.findall(subj)))
    for i, c in enumerate(ids):
        rest = subj.split(' ', 1)[-1]
        filed = re.search(rf'\b[Ff]ile[sd]? (\S+ )*?{c}\b', subj) is not None or rest.startswith('File')
        kind = 'filed' if filed and i > 0 or (filed and rest.startswith('File')) else 'commit' if i == 0 else 'mention'
        events.append(dict(src='git', card=c, date=d[:10], time=d[11:], kind=kind, what=subj,
                           sha=sha, heading=None, session=None, who=None, note=None))

work = [e for e in events if e['kind'] in ('card', 'task', 'commit')]

def mins(t):
    h, m = t.split(':'); return int(h) * 60 + int(m)

def hm(n):
    return f'{n // 60:02d}:{n % 60:02d}'

def dur(n):
    return f'{n // 60}:{n % 60:02d}'

def spans(es, gap=45):
    ts = sorted(mins(e['time']) for e in es)
    out = [[ts[0], ts[0]]]
    for t in ts[1:]:
        if t - out[-1][1] > gap: out.append([t, t])
        else: out[-1][1] = t
    return out

def link(c):
    return f'[[file:{HOME_REPO}/notes/{c}/index.org][{c}]]'

def title(c, w=48):
    t = titles.get(c, '(no card)')
    return t if len(t) <= w else t[:w - 1] + '…'

def cal(span, key, label):
    return f'[[cards:calendar/{span}/{key}.org][{label}]]'

def iso(d):
    y, w, _ = d.isocalendar(); return f'{y}-W{w:02d}'

def day_link(d, label=None):
    return cal('day', d.isoformat(), label or d.strftime('%a %d'))

def shade(n, top):
    if n == 0: return '·'
    return SHADE[min(4, 1 + (n * 4 - 1) // max(1, top))]

def by_card(es):
    g = collections.defaultdict(list)
    for e in es: g[e['card']].append(e)
    return g

def marks(es):
    st = [e['what'] for e in es if e['kind'] == 'card']
    return ('▶' if any(x.endswith('STARTED') for x in st) else '') + \
           ('✓' if any(x.endswith('DONE') for x in st) else '') + (' ' if st else '')

def states(es):
    return ', '.join(e['what'] for e in sorted(es, key=lambda e: e['time']) if e['kind'] == 'card')

def header(kind, title_, prev, up, nxt, extra=''):
    return f"""#+title: {title_}
#+startup: content
#+ov_link: prev {prev[0]}
#+ov_link: next {nxt[0]}
#+ov_link: up {up[0]}
#+ov_goto: date "Go to date: "

{cal(*prev[1:])}  ·  {cal(*up[1:])}  ·  {cal(*nxt[1:])}  ·  span: {kind}{extra}
"""

def bar(sp, start=360, end=1440, cell=60):
    n = (end - start) // cell
    row = ['·'] * n
    for a, b in sp:
        for i in range(max(0, (a - start) // cell), min(n, (b - start) // cell + 1)):
            row[i] = '█'
    return ''.join(row)

# ---------------------------------------------------------------- day view
def day_view(d):
    ds = d.isoformat()
    es = [e for e in work if e['date'] == ds]
    g = by_card(es)
    filed = sorted({e['card'] for e in events if e['date'] == ds and e['kind'] == 'filed'})
    total = sum(sum(b - a for a, b in spans(v)) for v in g.values())
    prev, nxt = d - dt.timedelta(1), d + dt.timedelta(1)
    out = [header('day', f'Logbook {ds} {d:%a}',
                  (f'cards:calendar/day/{prev}.org', 'day', prev.isoformat(), f'< {prev:%a %d}'),
                  (f'cards:calendar/week/{iso(d)}.org', 'week', iso(d), f'week {iso(d)}'),
                  (f'cards:calendar/day/{nxt}.org', 'day', nxt.isoformat(), f'{nxt:%a %d} >'),
                  '  ·  view: timeline')]
    out.append(f'{len(g)} cards, {sum(1 for e in es if e["kind"] == "commit")} commits, '
               f'≈{dur(total)} inferred work; {len(filed)} cards filed.\n')
    out.append('Timeline 06:00–24:00, one cell per hour:\n')
    out.append('| card | 06 09 12 15 18 21 | ≈work | commits | title (▶ started, ✓ closed) |')
    out.append('|-')
    rows = sorted(g.items(), key=lambda kv: min(mins(e['time']) for e in kv[1]))
    for c, v in rows:
        sp = spans(v)
        out.append(f'| {link(c)} | ={bar(sp)}= | {dur(sum(b - a for a, b in sp))} '
                   f'| {sum(1 for e in v if e["kind"] == "commit")} | {marks(v)}{title(c, 40)} |')
    out.append('')
    out.append('* Log by hour')
    hours = collections.defaultdict(list)
    for e in sorted(es, key=lambda e: e['time']):
        hours[e['time'][:2]].append(e)
    for h, hv in sorted(hours.items()):
        n = len(by_card(hv)); out.append(f'** {h}:00  ({n} card{"s" * (n != 1)})')
        for c, cv in by_card(hv).items():
            commits = [x for x in cv if x['kind'] == 'commit']
            st = [x for x in cv if x['kind'] == 'card']
            parts = []
            for x in st: parts.append(f'{x["time"]} State: {x["what"]}')
            if commits:
                parts.append(f'{commits[0]["time"]}–{commits[-1]["time"]} {len(commits)} commits')
            tasks = [x for x in cv if x['kind'] == 'task']
            if tasks: parts.append(f'{len(tasks)} task closes')
            out.append(f'- {link(c)} {title(c, 40)} — {"; ".join(parts)}')
    if filed:
        out.append('* Filed this day')
        out.append(', '.join(link(c) for c in filed))
    return '\n'.join(out) + '\n'

# ---------------------------------------------------------------- week view
def week_view(monday):
    days = [monday + dt.timedelta(i) for i in range(7)]
    keys = [x.isoformat() for x in days]
    es = [e for e in work if e['date'] in keys]
    g = by_card(es)
    pw, nw = monday - dt.timedelta(7), monday + dt.timedelta(7)
    month = monday.strftime('%Y-%m')
    out = [header('week', f'Logbook {iso(monday)} ({monday:%b %d}–{days[-1]:%b %d})',
                  (f'cards:calendar/week/{iso(pw)}.org', 'week', iso(pw), f'< {iso(pw)}'),
                  (f'cards:calendar/month/{month}.org', 'month', month, f'month {monday:%B}'),
                  (f'cards:calendar/week/{iso(nw)}.org', 'week', iso(nw), f'{iso(nw)} >'))]
    per_day = [by_card([e for e in es if e['date'] == k]) for k in keys]
    out.append('| ' + ' | '.join(day_link(x) for x in days) + ' |')
    out.append('| ' + ' | '.join(f'{len(p)} cards' for p in per_day) + ' |')
    out.append('| ' + ' | '.join(
        f'≈{dur(sum(sum(b - a for a, b in spans(v)) for v in p.values()))}' if p else '·'
        for p in per_day) + ' |')
    out.append('')
    counts = {c: collections.Counter(e['date'] for e in v) for c, v in g.items()}
    top = max((n for cnt in counts.values() for n in cnt.values()), default=1)
    ranked = sorted(g, key=lambda c: -sum(counts[c].values()))
    out.append(f'* Busiest cards ({min(20, len(ranked))} of {len(ranked)})')
    out.append('| card | Mo Tu We Th Fr Sa Su | events | title |')
    out.append('|-')
    for c in ranked[:20]:
        cells = ' '.join(shade(counts[c][k], top) * 2 for k in keys)
        out.append(f'| {link(c)} | ={cells}= | {sum(counts[c].values())} | {title(c, 44)} |')
    out.append('')
    for x, k, p in zip(days, keys, per_day):
        if not p:
            out.append(f'* {x:%a %d %b}  — no recorded work'); continue
        done = [c for c, v in p.items() if any(e['kind'] == 'card' and e['what'].endswith('DONE') for e in v)]
        out.append(f'* {day_link(x, x.strftime("%a %d %b"))}  {len(p)} cards, {len(done)} closed')
        for c, v in sorted(p.items(), key=lambda kv: min(e['time'] for e in kv[1])):
            sp = spans(v)
            t = ', '.join(f'{hm(a)}–{hm(b)}' if b > a else hm(a) for a, b in sp)
            mark = 'DONE ' if c in done else ''
            out.append(f'- {mark}{link(c)} {title(c, 44)} :: {t}')
    return '\n'.join(out) + '\n'

# ---------------------------------------------------------------- month view
def month_view(y, m):
    first = dt.date(y, m, 1)
    nxt = dt.date(y + (m == 12), m % 12 + 1, 1)
    prv = (first - dt.timedelta(1)).replace(day=1)
    per = collections.defaultdict(set); ev = collections.Counter()
    for e in work:
        if e['date'].startswith(f'{y}-{m:02d}'):
            per[e['date']].add(e['card']); ev[e['date']] += 1
    top = max((len(v) for v in per.values()), default=1)
    out = [header('month', f'Logbook {first:%B %Y}',
                  (f'cards:calendar/month/{prv:%Y-%m}.org', 'month', f'{prv:%Y-%m}', f'< {prv:%b}'),
                  (f'cards:calendar/year/{y}.org', 'year', str(y), f'year {y}'),
                  (f'cards:calendar/month/{nxt:%Y-%m}.org', 'month', f'{nxt:%Y-%m}', f'{nxt:%b} >'))]
    out.append('Cells: day, shade by cards worked, card count.\n')
    out.append('| week | Mon | Tue | Wed | Thu | Fri | Sat | Sun |')
    out.append('|-')
    d = first - dt.timedelta(first.weekday())
    while d < nxt:
        cells = []
        for i in range(7):
            x = d + dt.timedelta(i)
            if x.month != m:
                cells.append(''); continue
            n = len(per[x.isoformat()])
            if x > TODAY:
                cells.append(f'{x.day:2d}'); continue
            mark = ' ◀ today' if x == TODAY else ''
            cells.append(f'{day_link(x, f"{x.day:2d}")} {shade(n, top)} {n}{mark}' if n
                         else f'{x.day:2d} ·{mark}')
        out.append(f'| {cal("week", iso(d), iso(d)[5:])} | ' + ' | '.join(cells) + ' |')
        d += dt.timedelta(7)
    out.append('')
    g = by_card([e for e in work if e['date'].startswith(f'{y}-{m:02d}')])
    out.append('* Most active cards')
    for c in sorted(g, key=lambda c: -len({e['date'] for e in g[c]}))[:12]:
        dd = sorted({e['date'] for e in g[c]})
        out.append(f'- {link(c)} {title(c, 44)} :: {len(dd)} days, {dd[0][5:]}…{dd[-1][5:]}, {len(g[c])} events')
    closed = [(e['date'], e['card']) for e in work if e['kind'] == 'card' and e['what'].endswith('DONE')
              and e['date'].startswith(f'{y}-{m:02d}')]
    out.append(f'* Closed this month: {len(closed)} cards')
    out.append('Folded by default; one line per card with its closing note.')
    return '\n'.join(out) + '\n'

# ---------------------------------------------------------------- session view
def session_view(d):
    ds = d.isoformat()
    es = [e for e in work if e['date'] == ds and e['src'] == 'log']
    g = collections.defaultdict(list)
    for e in es: g[(e['who'] or '?', (e['session'] or '?')[:8])].append(e)
    out = [f'#+title: Logbook {ds} {d:%a} by session\n#+startup: content\n',
           f'{cal("day", ds, "timeline")}  ·  view: sessions\n',
           '| session | who | 06 09 12 15 18 21 | cards |', '|-']
    for (who, s), v in sorted(g.items(), key=lambda kv: min(e['time'] for e in kv[1])):
        out.append(f'| ={s}= | {who} | ={bar(spans(v, 60))}= | {len(by_card(v))} |')
    out.append('')
    for (who, s), v in sorted(g.items(), key=lambda kv: min(e['time'] for e in kv[1])):
        sp = spans(v, 60)
        out.append(f'* ={s}= {who}  {hm(sp[0][0])}–{hm(sp[-1][1])}')
        out.append(', '.join(link(c) for c in by_card(v)))
    return '\n'.join(out) + '\n'

OUT.mkdir(parents=True, exist_ok=True)
(OUT / 'mockup--day.org').write_text(day_view(dt.date(2026, 10, 6)))
(OUT / 'mockup--week.org').write_text(week_view(dt.date(2026, 9, 28)))
(OUT / 'mockup--month.org').write_text(month_view(2026, 10 if len(sys.argv) < 4 else int(sys.argv[3])))
(OUT / 'mockup--sessions.org').write_text(session_view(dt.date(2026, 10, 6)))
print('ok', len(events), 'events')
