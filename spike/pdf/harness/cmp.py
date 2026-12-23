import json,os,sys,glob
import numpy as np
from PIL import Image,ImageFilter
from concurrent.futures import ProcessPoolExecutor
E=['okular','poppler','mupdf','pdfium','hayro']
r=json.load(open('/tmp/g0/res-okular-hayro-mupdf-pdfium-poppler.json'))
pages={}
for x in r:
    if x['n']: pages.setdefault(x['f'],set()).update({0,x['n']//2,x['n']-1})
def load(e,f,p):
    q=f'/tmp/g0/out/{e}/{f}-{p}.ppm'
    try: return Image.open(q).convert('RGB')
    except Exception: return None
def one(a):
    f,p=a; im={e:load(e,f,p) for e in E}; full={e:i.size for e,i in im.items() if i}
    im={e:i.filter(ImageFilter.BoxBlur(1)).reduce(4) for e,i in im.items() if i}
    if not im: return None
    w=min(i.size[0] for i in im.values()); h=min(i.size[1] for i in im.values())
    ar={e:np.asarray(i.crop((0,0,w,h)),dtype=np.int16) for e,i in im.items()}
    out={'f':f,'p':p,'size':full,'missing':[e for e in E if e not in im],'ink':{e:round(float((a.min(2)<230).mean()),4) for e,a in ar.items()},'d':{}}
    es=list(ar)
    for i,x in enumerate(es):
        for y in es[i+1:]:
            ax,ay=ar[x],ar[y]; d=np.abs(ax-ay).max(2)
            # blocks that differ for good, not by antialiasing: also differ from the neighbourhood's best match
            bad=(d>60)
            n=max(1,int(((ax.min(2)<230)|(ay.min(2)<230)).sum()))
            out['d'][f'{x}/{y}']=round(float(bad.sum())/n,4)
    return out
if __name__=='__main__':
    jobs=[(f,p) for f,s in pages.items() for p in sorted(s)]
    with ProcessPoolExecutor(4) as ex: res=[x for x in ex.map(one,jobs,chunksize=8) if x]
    json.dump(res,open('/tmp/g0/cmp.json','w'))
    D={}
    for x in res:
        for k,v in x['d'].items(): D.setdefault(k,[]).append(v)
    for k,v in D.items(): v=np.array(v); print(k,'median',np.median(v).round(4),'p90',np.quantile(v,.9).round(3),'>5%',int((v>.05).sum()),'>20%',int((v>.2).sum()),'of',len(v))
