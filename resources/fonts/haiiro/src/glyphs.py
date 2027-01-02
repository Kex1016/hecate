"""The glyph drawings -> the four faces, each a dict {char: 16 rows of 8 ints}.

A drawing file holds blocks of "= <name> <first row>" followed by rows of "#" and "." (up to 8
wide). Names longer than one character (marks, dotless letters) are parts other glyphs are made
of. regular.txt is the master; bold.txt, italic.txt and bolditalic.txt override what differs.
box.txt overrides some of the generated line and block characters, in every face.
"""

import unicodedata
from pathlib import Path

W, H = 8, 16
HERE = Path(__file__).resolve().parent


def load(path):
    g = {}; name = None
    for line in open(HERE / path, encoding='utf-8'):
        line = line.rstrip('\n')
        if line.startswith('= '):
            _, name, row = line.split(' ')
            g[name] = [[0]*W for _ in range(H)]; r = int(row)
        elif line.startswith('#') and not set(line) <= set('#.'):
            continue
        elif line and name:
            assert len(line) <= W and set(line) <= set('#.'), (name, line)
            for x, ch in enumerate(line):
                if ch == '#': g[name][r][x] = 1
            r += 1
    return g

def union(*gs):
    return [[int(any(g[y][x] for g in gs)) for x in range(W)] for y in range(H)]

def shift(g, dx):
    out = [[0]*W for _ in range(H)]
    for y in range(H):
        for x in range(W):
            if g[y][x] and 0 <= x+dx < W: out[y][x+dx] = 1
    return out

def mark_rows(g):
    """The rows of a mark that stands free above its letter: the ink above the first empty row,
    where that row is among the top five and has ink under it. Empty when nothing stands free."""
    ink = [any(r) for r in g]
    for y in range(1, 5):
        if not ink[y] and any(ink[:y]) and any(ink[y+1:]):
            return [r for r in range(y) if ink[r]]
    return []

def italic(g, steps):
    """Slant: each row moves right by steps(y). A mark that would leave the cell moves less, all
    of its rows by the same amount, so an acute stays a slope and a diaeresis keeps both dots.
    Elsewhere a stroke that would leave the cell keeps its width and moves one pixel less, where
    the gap before it leaves room for that; otherwise it is cut at the edge."""
    out = [[0]*W for _ in range(H)]
    mark = mark_rows(g)
    over = max((max(x for x in range(W) if g[y][x]) + steps(y) - (W - 1) for y in mark), default=0)
    for y in range(H):
        dx = steps(y)
        if y in mark and over > 0: dx = max(0, dx - over)
        rs = runs(g[y])
        for i, (s, e) in enumerate(rs):
            d = dx
            if e + d > W - 1:
                gap = s - rs[i-1][1] - 1 if i else s
                if gap >= 2 and e + d - 1 <= W - 1: d -= 1
            for x in range(s, e + 1):
                out[y][min(W-1, x + d)] = 1
    return out

def runs(row):
    out = []; x = 0
    while x < len(row):
        if row[x]:
            s = x
            while x < len(row) and row[x]: x += 1
            out.append((s, x-1))
        else: x += 1
    return out

def heavy(g, vmin=4):
    out = [r[:] for r in g]
    for y in range(H):
        rs = runs(g[y][:7])
        for i, (s, e) in enumerate(rs):
            nxt = rs[i+1][0] if i+1 < len(rs) else None
            prv = rs[i-1][1] if i > 0 else None
            if nxt is not None:
                gap = nxt - e - 1
                if gap >= 2: out[y][e+1] = 1
                if gap >= 3: out[y][nxt-1] = 1
            if len(rs) == 1 and e - s + 1 <= 3:
                if s == 0: out[y][e+1] = 1
                elif e == 6: out[y][s-1] = 1
                else: out[y][s-1] = 1
            elif nxt is None and prv is not None and e < 6 and e - s + 1 <= 2:
                pass
    # thicken bars vertically, inward
    for x in range(7):
        col = [g[y][x] for y in range(H)]
        rs = runs(col)
        for i in range(len(rs)-1):
            e = rs[i][1]; nxt = rs[i+1][0]; gap = nxt - e - 1
            def bar(y):
                return any(a <= x <= b and b - a >= 2 for a, b in runs(g[y][:7]))
            if gap >= vmin:
                if bar(e): out[e+1][x] = 1
                if bar(nxt): out[nxt-1][x] = 1
    return out


MARK = {0x300:'grave',0x301:'acute',0x302:'circ',0x303:'tilde',0x304:'macron',0x306:'breve',0x307:'dot',
        0x308:'dieresis',0x30A:'ring',0x30B:'hungar',0x30C:'caron',0x327:'cedilla',0x328:'ogonek',0x326:'commabelow'}
BELOW = {'cedilla','ogonek','commabelow'}
TALL = set('bdfhklt')
DX = {('a','ogonek'):1,('A','ogonek'):1,('u','ogonek'):1,('E','ogonek'):1,('t','cedilla'):1,('t','commabelow'):1,
      ('T','cedilla'):0,('l','commabelow'):1,('r','commabelow'):-2,('L','commabelow'):0,('R','commabelow'):0,
      ('j','circ'):1,('J','circ'):2,('i','ogonek'):0}
RANGES = list(range(0xC0, 0x180)) + [0x218,0x219,0x21A,0x21B]

def comp_table():
    out = {'i': ('dotlessi', [('ldot',0)]), 'j': ('dotlessj', [('ldot',1)])}
    for cp in RANGES:
        ch = chr(cp); d = unicodedata.decomposition(ch).split()
        if len(d) != 2 or d[0].startswith('<'): continue
        base, m = chr(int(d[0],16)), MARK.get(int(d[1],16))
        if m is None: continue
        if m == 'cedilla' and base in 'GgKkLlNnRr': m = 'commabelow'
        if ch == 'ģ': out[ch] = ('g', [('commaabove',0)]); continue
        dx = DX.get((base, m), 0)
        if m in BELOW: out[ch] = (base, [(m, dx)]); continue
        b = base
        if base == 'i': b = 'dotlessi'
        if base == 'j': b = 'dotlessj'
        pre = 'c' if (base.isupper() or base in TALL) else 'l'
        out[ch] = (b, [(pre + m, dx)])
    return out
COMP = comp_table()

def compose(g):
    g = dict(g)
    for ch, (b, marks) in COMP.items():
        if ch in g: continue
        g[ch] = union(g[b], *[shift(g[m], dx) for m, dx in marks])
    g[' '] = [[0]*W for _ in range(H)]; g['\u00a0'] = g[' ']
    g['ı'] = g['dotlessi']; g['ȷ'] = g['dotlessj']; g['Đ'] = g['Ð']
    return g

# ---- box drawing, blocks: the same in every face ----
def blank(): return [[0]*W for _ in range(H)]
def rect(g, x0, x1, y0, y1):
    for y in range(max(0,y0), min(H,y1+1)):
        for x in range(max(0,x0), min(W,x1+1)): g[y][x] = 1
VX = {1:(3,4), 2:(2,5)}      # light, heavy vertical columns
HY = {1:(7,7), 2:(6,8)}      # light, heavy horizontal rows
def box(l, r, u, d):
    """Arms: 0 none, 1 light, 2 heavy, 3 double."""
    g = blank(); fat = blank(); chan = blank()
    for arm, k in (('l',l),('r',r),('u',u),('d',d)):
        if k in (1,2):
            x0,x1 = VX[k]; y0,y1 = HY[k]
            if arm == 'l': rect(g, 0, 4, y0, y1)
            if arm == 'r': rect(g, 3, 7, y0, y1)
            if arm == 'u': rect(g, x0, x1, 0, 7)
            if arm == 'd': rect(g, x0, x1, 7, 15)
        elif k == 3:
            if arm == 'l': rect(fat, 0, 6, 6, 8); rect(chan, 0, 4, 7, 7)
            if arm == 'r': rect(fat, 2, 7, 6, 8); rect(chan, 4, 7, 7, 7)
            if arm == 'u': rect(fat, 2, 6, 0, 8); rect(chan, 4, 4, 0, 7)
            if arm == 'd': rect(fat, 2, 6, 6, 15); rect(chan, 4, 4, 7, 15)
    dbl = [[int(fat[y][x] and not chan[y][x]) for x in range(W)] for y in range(H)]
    if any(k == 3 for k in (l,r,u,d)):
        # single arms stop at the double body
        for y in range(H):
            for x in range(W):
                if g[y][x] and fat[y][x]: g[y][x] = 0
    return union(g, dbl)
BOX = {}
def _b(cp, l, r, u, d): BOX[chr(cp)] = box(l, r, u, d)
# light/heavy family U+2500..254B: (l, r, u, d)
_tbl = {0x2500:(1,1,0,0),0x2501:(2,2,0,0),0x2502:(0,0,1,1),0x2503:(0,0,2,2),
 0x250C:(0,1,0,1),0x250D:(0,2,0,1),0x250E:(0,1,0,2),0x250F:(0,2,0,2),
 0x2510:(1,0,0,1),0x2511:(2,0,0,1),0x2512:(1,0,0,2),0x2513:(2,0,0,2),
 0x2514:(0,1,1,0),0x2515:(0,2,1,0),0x2516:(0,1,2,0),0x2517:(0,2,2,0),
 0x2518:(1,0,1,0),0x2519:(2,0,1,0),0x251A:(1,0,2,0),0x251B:(2,0,2,0),
 0x251C:(0,1,1,1),0x251D:(0,2,1,1),0x251E:(0,1,2,1),0x251F:(0,1,1,2),0x2520:(0,1,2,2),0x2521:(0,2,2,1),0x2522:(0,2,1,2),0x2523:(0,2,2,2),
 0x2524:(1,0,1,1),0x2525:(2,0,1,1),0x2526:(1,0,2,1),0x2527:(1,0,1,2),0x2528:(1,0,2,2),0x2529:(2,0,2,1),0x252A:(2,0,1,2),0x252B:(2,0,2,2),
 0x252C:(1,1,0,1),0x252D:(2,1,0,1),0x252E:(1,2,0,1),0x252F:(2,2,0,1),0x2530:(1,1,0,2),0x2531:(2,1,0,2),0x2532:(1,2,0,2),0x2533:(2,2,0,2),
 0x2534:(1,1,1,0),0x2535:(2,1,1,0),0x2536:(1,2,1,0),0x2537:(2,2,1,0),0x2538:(1,1,2,0),0x2539:(2,1,2,0),0x253A:(1,2,2,0),0x253B:(2,2,2,0),
 0x253C:(1,1,1,1),0x253D:(2,1,1,1),0x253E:(1,2,1,1),0x253F:(2,2,1,1),0x2540:(1,1,2,1),0x2541:(1,1,1,2),0x2542:(1,1,2,2),
 0x2543:(2,1,2,1),0x2544:(1,2,2,1),0x2545:(2,1,1,2),0x2546:(1,2,1,2),0x2547:(2,2,2,1),0x2548:(2,2,1,2),0x2549:(2,1,2,2),0x254A:(1,2,2,2),0x254B:(2,2,2,2),
 0x2550:(3,3,0,0),0x2551:(0,0,3,3),0x2552:(0,3,0,1),0x2553:(0,1,0,3),0x2554:(0,3,0,3),0x2555:(3,0,0,1),0x2556:(1,0,0,3),0x2557:(3,0,0,3),
 0x2558:(0,3,1,0),0x2559:(0,1,3,0),0x255A:(0,3,3,0),0x255B:(3,0,1,0),0x255C:(1,0,3,0),0x255D:(3,0,3,0),
 0x255E:(0,3,1,1),0x255F:(0,1,3,3),0x2560:(0,3,3,3),0x2561:(3,0,1,1),0x2562:(1,0,3,3),0x2563:(3,0,3,3),
 0x2564:(3,3,0,1),0x2565:(1,1,0,3),0x2566:(3,3,0,3),0x2567:(3,3,1,0),0x2568:(1,1,3,0),0x2569:(3,3,3,0),
 0x256A:(3,3,1,1),0x256B:(1,1,3,3),0x256C:(3,3,3,3),
 0x256D:(0,1,0,1),0x256E:(1,0,0,1),0x256F:(1,0,1,0),0x2570:(0,1,1,0),
 0x2574:(1,0,0,0),0x2575:(0,0,1,0),0x2576:(0,1,0,0),0x2577:(0,0,0,1),0x2578:(2,0,0,0),0x2579:(0,0,2,0),0x257A:(0,2,0,0),0x257B:(0,0,0,2),
 0x257C:(1,2,0,0),0x257D:(0,0,1,2),0x257E:(2,1,0,0),0x257F:(0,0,2,1)}
for cp, a in _tbl.items(): _b(cp, *a)
def _dash(cp, k, horiz, n):
    g = box(k,k,0,0) if horiz else box(0,0,k,k)
    span = W if horiz else H; seg = span // n
    for i in range(span):
        if i % seg == seg - 1:
            for j in range(H if horiz else W):
                if horiz: g[j][i] = 0
                else: g[i][j] = 0
    BOX[chr(cp)] = g
for cp, k, hz, n in ((0x2504,1,1,4),(0x2505,2,1,4),(0x2506,1,0,4),(0x2507,2,0,4),(0x2508,1,1,4),(0x2509,2,1,4),(0x250A,1,0,4),(0x250B,2,0,4),
                     (0x254C,1,1,2),(0x254D,2,1,2),(0x254E,1,0,2),(0x254F,2,0,2)):
    _dash(cp, k, hz, n)
def _diag(up):
    g = blank()
    for y in range(H):
        x = (H-1-y)//2 if up else y//2
        g[y][x] = 1
    return g
BOX['╱'] = _diag(True); BOX['╲'] = _diag(False); BOX['╳'] = union(BOX['╱'], BOX['╲'])
def _blk(cp, x0, x1, y0, y1): g = blank(); rect(g, x0, x1, y0, y1); BOX[chr(cp)] = g
_blk(0x2580,0,7,0,7); _blk(0x2588,0,7,0,15); _blk(0x258C,0,3,0,15); _blk(0x2590,4,7,0,15)
for i in range(1,8): _blk(0x2580+i, 0,7, 16-2*i, 15)      # lower eighths
for i in range(1,8): _blk(0x2590-i, 0,i-1, 0,15) if i != 4 else None   # left eighths: 258F=1/8 .. 2589=7/8
_blk(0x2594,0,7,0,1); _blk(0x2595,7,7,0,15)
def _shade(cp, f):
    g = blank()
    for y in range(H):
        for x in range(W):
            if f(x, y): g[y][x] = 1
    BOX[chr(cp)] = g
_shade(0x2591, lambda x,y: (x % 2 == 0 and y % 2 == 0) and ((x//2 + y//2) % 2 == 0))
_shade(0x2592, lambda x,y: (x + y) % 2 == 0)
_shade(0x2593, lambda x,y: not ((x % 2 == 0 and y % 2 == 0) and ((x//2 + y//2) % 2 == 0)))
_Q = {0x2596:[2],0x2597:[3],0x2598:[0],0x2599:[0,2,3],0x259A:[0,3],0x259B:[0,1,2],0x259C:[0,1,3],0x259D:[1],0x259E:[1,2],0x259F:[1,2,3]}
for cp, qs in _Q.items():
    g = blank()
    for q in qs: rect(g, 4*(q % 2), 4*(q % 2)+3, 8*(q//2), 8*(q//2)+7)
    BOX[chr(cp)] = g
# box.txt holds the ones drawn by hand: round corners, dashes, mixed double and single lines, shades
BOX.update(load('box.txt'))

FIXED = set('←→↑↓↔■□●○▶◀▲▼★♪♥♦☼✓✗') | set(BOX)
MARKS = {'lacute','cacute','ldieresis','cdieresis','lhungar','chungar','ldot','cdot','lcaron','ccaron','lring','cring','ogonek',
         'lgrave','cgrave','lcirc','ccirc','ltilde','ctilde','lmacron','cmacron','lbreve','cbreve','cedilla','commabelow','commaabove'}
SAME = set('%©®¼½¾™ªº¹²³œæ…@¤§¶•')
UPRIGHT = set('–—')        # a slanted dash is the same dash moved, and both would end at the cell's edge
def slant(y): return 2 if y <= 4 else (1 if y <= 8 else 0)

def faces():
    reg = load('regular.txt')
    bold = {k: (v if (k in MARKS or k in FIXED or k in SAME) else heavy(v)) for k, v in reg.items()}
    bold.update(load('bold.txt'))
    itov = load('italic.txt'); biov = load('bolditalic.txt')
    it = dict(reg); it.update(itov)
    bi = dict(bold); bi.update({k: heavy(v) for k, v in itov.items()}); bi.update(biov)
    out = {}
    for name, src, sl in (('Regular', reg, 0), ('Bold', bold, 0), ('Italic', it, 1), ('BoldItalic', bi, 1)):
        g = compose(src)
        g = {k: v for k, v in g.items() if len(k) == 1}
        if sl: g = {k: (v if k in FIXED or k in UPRIGHT else italic(v, slant)) for k, v in g.items()}
        g.update(BOX)
        out[name] = g
    return out
