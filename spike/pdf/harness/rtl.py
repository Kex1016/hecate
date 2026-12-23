import json,unicodedata,re
words=['الإعلان','العالمي','لحقوق','الإنسان','المتحدة','الأمم']
import subprocess,os
env=dict(os.environ,PDFIUM_LIB='/nix/store/cw12h22zwsd3cc6k185bcrkjywm5yimb-pdfium-8066/lib')
def n(s): return unicodedata.normalize('NFKC',re.sub('[\u200e\u200f\u202a-\u202e\u0640]','',s))
for f,ws,pp in [('rtl__un-ar.pdf',words,[0,1,2,3,4,5,10,20,30]),('rtl__rtl-arabluatex.pdf',['العربية','كتاب','قال'],list(range(0,81,3))),('rtl__hebrew.pdf',['שלום','ברא','אלהים','את'],[0,1,2,3])]:
    for e in ['poppler','mupdf','pdfium','hayro']:
        o=json.loads(subprocess.run(['/tmp/g0/bin/e-'+e,'text','/tmp/g0/set/'+f,*map(str,pp)],capture_output=True,env=env).stdout)
        t=n(''.join(c for p in o['pages'] for c,b in p.get('chars',[])))
        print(f,e,{w:(t.count(n(w)),t.count(n(w)[::-1])) for w in ws},'rtl letters',len(re.findall('[\u0590-\u06ff]',t)))
