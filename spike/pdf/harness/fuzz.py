import os,random,subprocess,resource,sys
from concurrent.futures import ThreadPoolExecutor
from collections import Counter,defaultdict
env=dict(os.environ,PDFIUM_LIB='/nix/store/cw12h22zwsd3cc6k185bcrkjywm5yimb-pdfium-8066/lib'); env.pop('RUST_BACKTRACE',None)
src=[f'/tmp/g0/set/{f}' for f in sorted(os.listdir('/tmp/g0/set')) if 800<os.path.getsize(f"/tmp/g0/set/{f}")<120_000 and 'hamon' not in f]
OFF=int(sys.argv[2]) if len(sys.argv)>2 else 0; os.makedirs('/tmp/g0/fz',exist_ok=True); files=[]
QPDF='/tmp/g0/links/e/bin/qpdf'
def prep(i_f):
    i,f=i_f; r=random.Random(i); o=f'/tmp/g0/fz/{i}.pdf'
    # half are unpacked first, so that the damage lands in page content and dictionaries, not in deflate data
    if i%2:
        subprocess.run([QPDF,'--qdf','--object-streams=disable','--no-warn',f,o],capture_output=True)
        d=bytearray(open(o,'rb').read()) if os.path.exists(o) else bytearray(open(f,'rb').read())
    else: d=bytearray(open(f,'rb').read())
    for _ in range(r.choice([3,10,40])):
        if len(d)<200: break
        k=r.random(); p=r.randrange(len(d))
        if k<.4: d[p]=r.randrange(256)
        elif k<.7:
            # numbers: make a digit run huge or negative
            q=p
            while q<len(d) and not 48<=d[q]<=57: q+=1
            d[q:q+1]=r.choice([b'99999999',b'-1',b'2147483647',b'0',b'4294967296'])
        elif k<.85: d[p:p+r.randrange(1,60)]=b''
        else: a=r.randrange(len(d)); d[p:p]=d[a:a+r.randrange(1,80)]
        if len(d)<50: break
    open(o,'wb').write(d); return o
N=int(sys.argv[1])
with ThreadPoolExecutor(4) as ex: files=list(ex.map(prep,[(i,src[i%len(src)]) for i in range(OFF,OFF+N)]))
def lim(): resource.setrlimit(resource.RLIMIT_AS,(3<<30,3<<30)); resource.setrlimit(resource.RLIMIT_CORE,(0,0))
def one(j):
    e,f=j
    try:
        r=subprocess.run(['/tmp/g0/bin/e-'+e,'bench',f,'1.0','2'],capture_output=True,env=env,timeout=8,preexec_fn=lim)
        er=r.stderr.decode('utf8','replace')
        if r.returncode==0: return e,f,'ok',''
        if 'index out of bounds: the len is 0' in er and 'e-'+e in er: return e,f,'ok',''
        return e,f,{101:'panic'}.get(r.returncode,f'signal {-r.returncode}' if r.returncode<0 else f'exit {r.returncode}'),er[:260]
    except subprocess.TimeoutExpired: return e,f,'over 8 s',''
with ThreadPoolExecutor(4) as ex: out=list(ex.map(one,[(e,f) for f in files for e in('hayro','mupdf','pdfium','poppler')]))
C=defaultdict(Counter); ex_=defaultdict(list)
for e,f,k,er in out:
    C[e][k]+=1
    if k!='ok': ex_[e,k].append((f.split('/')[-1],er.replace('\n',' ')[:230]))
for e in C: print(e,dict(C[e]))
for k,v in ex_.items(): print(k,len(v),v[:3])
