import json
r=json.load(open('/tmp/g0/cmp.json')); T=0.015
G=[('poppler*',['okular','poppler']),('mupdf',['mupdf']),('pdfium',['pdfium']),('hayro',['hayro'])]
from collections import Counter,defaultdict
c=Counter(); L=defaultdict(list); split=0; ok=0
def d(x,a,b): return x['d'].get(f'{a}/{b}',x['d'].get(f'{b}/{a}'))
for x in r:
    e=[g for g in ('okular','mupdf','pdfium','hayro') if g in x['ink']]
    out=[]
    for a in e:
        o=[b for b in e if b!=a]
        far=[d(x,a,b)>T for b in o]
        rest=[d(x,p,q)<=T for i,p in enumerate(o) for q in o[i+1:]]
        if far and all(far) and len(o)>=2 and all(rest): out.append(a)
    allok=all(d(x,p,q)<=T for i,p in enumerate(e) for q in e[i+1:])
    if allok: ok+=1
    elif out: c[out[0]]+=1; L[out[0]].append((round(min(d(x,out[0],b) for b in e if b!=out[0]),2),x['f'],x['p']))
    else: split+=1; L['split'].append((round(max(x['d'].values()),2),x['f'],x['p']))
print('pages',len(r),'all agree',ok,'odd one out',dict(c),'split',split)
for k,v in L.items(): print('##',k,len(v)); print(' '.join(f'{a}:{f}@{p}' for a,f,p in sorted(v,reverse=True)))
