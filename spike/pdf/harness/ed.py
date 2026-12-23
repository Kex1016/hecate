from PIL import Image
a=[Image.open('/tmp/g0/edo-'+e+'.ppm').crop((0,0,680,350)) for e in ('mupdf','pdfium')]; b=Image.open('/tmp/g0/epub.png').convert('RGB')
im=Image.new('RGB',(680+490,720),'white'); im.paste(a[0],(0,0)); im.paste(a[1],(0,360)); im.paste(b,(685,0)); im.save('/tmp/g0/ed.png')
