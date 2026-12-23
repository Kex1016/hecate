import json,os,subprocess,sys,statistics as st
env=dict(os.environ,PDFIUM_LIB='/nix/store/cw12h22zwsd3cc6k185bcrkjywm5yimb-pdfium-8066/lib')
E=['hayro','mupdf','pdfium','poppler']; S=json.load(open('/tmp/g0/set.json'))
def b(e,f,*a,pw=None):
    ev=dict(env); 
    if pw: ev['PDF_PASSWORD']=pw
    try: return json.loads(subprocess.run(['/tmp/g0/bin/e-'+e,a[0],(f if f[0]=='/' else '/tmp/g0/set/'+f),*a[1:]],capture_output=True,env=ev,timeout=25).stdout)
    except Exception as x: return {'fail':str(x)[:80]}
out={}
if sys.argv[1]=='big':
    for f in ['document__nist-800-53.pdf','document__freeculture.pdf','document__pg.pdf','/tmp/g0/big/latex__memoir.pdf','/tmp/g0/big/scan-origin.pdf','/tmp/g0/big/scan-nasa3.pdf','document__irs-p17.pdf']:
        for e in E:
            r=[b(e,f,'bench','2.0','13') for _ in range(3)]; j=b(e,f,'jump','2.0')
            r=[x for x in r if 'first' in x]
            each=[st.median(x) for x in zip(*[x['each'] for x in r])]
            q=dict(open=st.median(x['open'] for x in r),first=st.median(x['first'] for x in r),page=round(st.median(each),1),worst=round(max(each),1),jump=round(st.median(j.get('each',[0])),1),jworst=max(j.get('each',[0])),mb=round(max(x['peak_kb'] for x in r)/1024))
            out[f'{f}|{e}']=q; print(f.split('/')[-1][:28],e,q,flush=True)
    json.dump(out,open('/tmp/g0/bench-big.json','w'))
else:
    for s in S:
        for e in E: out[f"{s['name']}|{e}"]=b(e,s['name'],'bench','2.0','3',pw=s['pw'])
    json.dump(out,open('/tmp/g0/bench-all.json','w'))
    import collections
    for e in E:
        v=[x for k,x in out.items() if k.endswith('|'+e) and 'first' in x]
        f=sorted(x['first'] for x in v); m=sorted(x['peak_kb']/1024 for x in v)
        print(e,'opened',len(v),'first ms: median',f[len(f)//2],'p90',f[int(len(f)*.9)],'p99',f[int(len(f)*.99)],'max',f[-1],'>200ms',sum(x>200 for x in f),'>1s',sum(x>1000 for x in f),'| MB median',round(m[len(m)//2]),'p90',round(m[int(len(m)*.9)]),'max',round(m[-1]))
        print('   slowest',sorted(((x['first'],k.split('|')[0]) for k,x in out.items() if k.endswith('|'+e) and 'first' in x),reverse=True)[:5],'failed',[k for k,x in out.items() if k.endswith('|'+e) and 'fail' in x])
