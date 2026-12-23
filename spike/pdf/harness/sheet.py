import json,sys
from PIL import Image,ImageDraw
E=['okular','poppler','mupdf','pdfium','hayro']
out=sys.argv[1]; items=sys.argv[2:]; W=300;H=330
im=Image.new('RGB',(W*5,(H+14)*len(items)),(200,200,220)); d=ImageDraw.Draw(im)
for r,i in enumerate(items):
    f,p=i.rsplit('@',1)
    for c,e in enumerate(E):
        d.text((c*W+3,r*(H+14)),(f.split('__')[1][:28]+'@'+p+' ' if c==0 else '')+e,fill=(160,0,0))
        try: t=Image.open(f'/tmp/g0/out/{e}/{f}-{p}.ppm').convert('RGB')
        except Exception: continue
        t.thumbnail((W-4,H-4)); im.paste(t,(c*W+2,r*(H+14)+13))
im.save(out)
