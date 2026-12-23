import json,subprocess,urllib.parse
from concurrent.futures import ThreadPoolExecutor
def get(u): 
    r=subprocess.run(['curl','-sL','-m','25',u],capture_output=True).stdout
    try: return json.loads(r)
    except Exception: return {}
qs=[('scan','collection:americana AND mediatype:texts AND language:eng AND date:[1850-01-01 TO 1920-01-01] AND imagecount:[8 TO 60]',14),
    ('scanhe','mediatype:texts AND language:heb AND imagecount:[4 TO 120]',6),
    ('scanar','mediatype:texts AND language:ara AND imagecount:[4 TO 120]',8),
    ('scanja','mediatype:texts AND language:jpn AND imagecount:[4 TO 80]',4)]
jobs=[]
def one(a):
    tag,i=a
    m=get(f'https://archive.org/metadata/{i}')
    for f in m.get('files',[]):
        if f['name'].lower().endswith('.pdf') and int(f.get('size',0))<15e6 and not f.get('private'):
            out=f"{tag}-{i[:28]}.pdf"
            subprocess.run(['./fetch.sh',out,f"https://archive.org/download/{i}/"+urllib.parse.quote(f['name']),'real']); return
for t,q,n in qs:
    d=get('https://archive.org/advancedsearch.php?'+urllib.parse.urlencode({'q':q,'fl[]':'identifier','rows':n,'output':'json','sort[]':'downloads desc'}))
    jobs+=[(t,x['identifier']) for x in d.get('response',{}).get('docs',[])]
print(len(jobs))
with ThreadPoolExecutor(16) as p: list(p.map(one,jobs))
