import json
from collections import Counter
r=json.load(open('/tmp/g0/res-okular-hayro-mupdf-pdfium-poppler.json'))
N={}
for x in r: N.setdefault(x['f'],{})[x['e']]=x
for e in 'hayro mupdf pdfium poppler'.split():
    b=[x for x in r if x['e']==e]
    print(e,'rc',Counter(str(x['rc']) for x in b),'render',Counter(str(x.get('render_rc')) for x in b),'text',Counter(str(x.get('text_rc')) for x in b),'perr',sum('error' in p for x in b for p in x.get('render',[])))
print('page count differs:')
for f,d in N.items():
    v={e:d[e]['n'] for e in d}
    if len(set(v.values()))>1: print(' ',f,v,{e:d[e]['info'].get('open_error') or (d[e].get('err') or '')[-60:] for e in d if e!='okular' and not d[e]['n']})
for x in r:
    for k in('rc','render_rc','text_rc'):
        if x.get(k) not in(0,None) and x['e']!='okular': print(k,x['e'],x['f'],x[k],(x.get('err') or x.get('rerr') or x.get('terr') or '')[-160:].replace('\n',' '))
