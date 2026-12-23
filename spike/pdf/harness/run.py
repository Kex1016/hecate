import json,os,subprocess,sys,time
from concurrent.futures import ThreadPoolExecutor
S=json.load(open('/tmp/g0/set.json')); META={os.path.basename(x['f']):x['pages'] for x in json.load(open('/tmp/g0/meta.json'))}
env=dict(os.environ,PDFIUM_LIB='/nix/store/cw12h22zwsd3cc6k185bcrkjywm5yimb-pdfium-8066/lib')
OUT='/tmp/g0/out'; ENG=sys.argv[1].split(',')
def sh(a,e,to=30):
    t=time.time()
    try: r=subprocess.run(a,capture_output=True,env=e,timeout=to); return r.returncode,r.stdout,r.stderr[-300:].decode('utf8','replace'),time.time()-t
    except subprocess.TimeoutExpired: return 'timeout',b'','',to
def one(j):
    e,s=j; f='/tmp/g0/set/'+s['name']; ev=dict(env)
    if s['pw']: ev['PDF_PASSWORD']=s['pw']
    b=f"{OUT}/{e}/{s['name']}"; r={'e':e,'f':s['name'],'cat':s['cat']}
    if e=='okular':
        a=['/tmp/g0/links/e/bin/pdfinfo']+(['-upw',s['pw']] if s['pw'] else [])+[f]
        c,o,er,t=sh(a,ev); n=0
        for l in o.decode('utf8','replace').splitlines():
            if l.startswith('Pages:'): n=int(l.split()[1])
        r['n']=n; r['rc']=c
        for p in sorted({0,n//2,n-1}) if n else []:
            c,o,er,t=sh(['/tmp/g0/links/e/bin/pdftoppm','-r','96','-cropbox','-f',str(p+1),'-l',str(p+1),'-singlefile']+(['-upw',s['pw']] if s['pw'] else [])+[f,f'{b}-{p}'],ev)
        return r
    c,o,er,t=sh(['/tmp/g0/bin/e-'+e,'info',f],ev); r['rc']=c; r['info_s']=round(t,2)
    try: r['info']=json.loads(o)
    except Exception: r['info']={}; r['err']=er
    n=r['info'].get('n',0); r['n']=n
    if n:
        ps=[str(p) for p in sorted({0,n//2,n-1})]
        c,o,er,t=sh(['/tmp/g0/bin/e-'+e,'render',f,b,'1.3333334',*ps],ev); r['render_rc']=c
        try: r['render']=json.loads(o)['pages']
        except Exception: r['rerr']=er
        c,o,er,t=sh(['/tmp/g0/bin/e-'+e,'text',f,*ps],ev); r['text_rc']=c
        open(b+'.text.json','wb').write(o)
        if c!=0: r['terr']=er
    return r
for e in ENG: os.makedirs(f'{OUT}/{e}',exist_ok=True)
import re
jobs=[(e,s) for s in S for e in ENG]
with ThreadPoolExecutor(4) as p: res=list(p.map(one,jobs))
json.dump(res,open(f'/tmp/g0/res-{"-".join(ENG)}.json','w'),ensure_ascii=False)
