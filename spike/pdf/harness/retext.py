
import json,os,subprocess
from concurrent.futures import ThreadPoolExecutor
S=json.load(open('/tmp/g0/set.json')); R={(x['e'],x['f']):x['n'] for x in json.load(open('/tmp/g0/res-okular-hayro-mupdf-pdfium-poppler.json'))}
def one(j):
    e,s=j; n=R[(e,s['name'])]; f='/tmp/g0/set/'+s['name']
    if not n: return
    ev=dict(os.environ); 
    if s['pw']: ev['PDF_PASSWORD']=s['pw']
    r=subprocess.run(['/tmp/g0/bin/e-'+e,'text',f]+[str(p) for p in sorted({0,n//2,n-1})],capture_output=True,env=ev,timeout=30)
    open(f"/tmp/g0/out/{e}/{s['name']}.text.json",'wb').write(r.stdout)
with ThreadPoolExecutor(4) as p: list(p.map(one,[(e,s) for e in('hayro','poppler') for s in S]))
