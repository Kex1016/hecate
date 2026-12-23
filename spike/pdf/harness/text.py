import json,unicodedata,re
from collections import Counter,defaultdict
from concurrent.futures import ProcessPoolExecutor
import numpy as np
S=json.load(open('/tmp/g0/set.json')); E=['poppler','mupdf','pdfium','hayro']
def load(e,f):
    try: d=json.load(open(f'/tmp/g0/out/{e}/{f}.text.json'))
    except Exception: return {}
    out={}
    for p in d.get('pages',[]):
        ch=[]
        for c,b in p.get('chars',[]):
            ch.append((c,b))
        out[p['page']]=(ch,p.get('ms',0))
    return out
def norm(s): return unicodedata.normalize('NFKC',s).replace('\u00ad','').replace('\u200b','')
def f1(a,b):
    n=sum((a&b).values()); t=sum(a.values())+sum(b.values()); return 2*n/t if t else 1.0
def one(s):
    d={e:load(e,s['name']) for e in E}; rows=[]
    for p in set().union(*[set(v) for v in d.values()]):
        T={}; 
        for e in E:
            if p in d[e]:
                ch=d[e][p][0]; t=norm(''.join(c for c,b in ch)); T[e]=(t,ch)
        def feat(t): 
            z=re.sub(r'\s+','',t); return Counter(z),Counter(z[i:i+5] for i in range(max(0,len(z)-4))),Counter(t.split())
        F={e:feat(T[e][0]) for e in T}
        L={e:sum(F[e][0].values()) for e in T}
        if max(L.values(),default=0)<40: continue
        r={'f':s['name'],'cat':s['cat'],'p':p,'len':L,'bad':{e:T[e][0].count('\ufffd') for e in T},'ms':{e:d[e][p][1] for e in T}}
        for i,a in enumerate(E):
            for b in E[i+1:]:
                if a in F and b in F:
                    r[f'{a}/{b}']=[round(f1(x,y),3) for x,y in zip(F[a],F[b])]
                    # boxes: same character, centre within 3 pt
                    A=defaultdict(list)
                    for c,bx in T[b][1]:
                        if c.strip(): A[norm(c)].append(((bx[0]+bx[2])/2,(bx[1]+bx[3])/2))
                    A={k:np.array(v) for k,v in A.items()}; hit=tot=0
                    for c,bx in T[a][1][:3000]:
                        c=norm(c)
                        if c.strip() and c in A:
                            tot+=1; q=np.abs(A[c]-np.array([(bx[0]+bx[2])/2,(bx[1]+bx[3])/2])); hit+=bool(((q[:,0]<3)&(q[:,1]<6)).any())
                    r[f'{a}/{b}'].append(round(hit/tot,3) if tot else None)
        rows.append(r)
    return rows
if __name__=='__main__':
    with ProcessPoolExecutor(4) as ex: R=[r for x in ex.map(one,S,chunksize=4) for r in x]
    json.dump(R,open('/tmp/g0/text.json','w'),ensure_ascii=False)
    print('text pages',len(R))
    for cat in ['all','latex','document','form','scan','rtl','cjk+','encrypted','broken']:
        X=[r for r in R if cat=='all' or r['cat']==cat]
        for k in ['poppler/mupdf','poppler/pdfium','mupdf/pdfium','poppler/hayro','mupdf/hayro']:
            v=[r[k] for r in X if k in r]
            if v: print(f"{cat:9} {k:15} n={len(v):3} chars {np.mean([x[0] for x in v]):.3f} order {np.mean([x[1] for x in v]):.3f} words {np.mean([x[2] for x in v]):.3f} boxes {np.mean([x[3] for x in v if x[3] is not None]):.3f}")
    for e in E: print(e,'text ms median',np.median([r['ms'][e] for r in R if e in r['ms']]),'max',max(r['ms'][e] for r in R if e in r['ms']),'unknown',sum(r['bad'].get(e,0) for r in R),'pages with none',sum(r['len'].get(e,0)==0 for r in R))
