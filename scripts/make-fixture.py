from pathlib import Path
from PIL import Image, PngImagePlugin
root=Path('shared/test-vectors')
img=Image.new('RGBA',(320,240))
img.putdata([((x*7+y)%256,(x+y*9)%256,(x*2+y*3)%256,0 if (x+y)%11==0 else (128 if (x+y)%7==0 else 255)) for y in range(240) for x in range(320)])
exif=Image.Exif()
exif[274]=6
exif[272]='SYNTHETIC-K2-CAMERA'
exif[34853]={1:'N',2:(1.0,2.0,3.0),3:'E',4:(4.0,5.0,6.0)}
text=PngImagePlugin.PngInfo()
text.add_text('Comment','SYNTHETIC-K2-COMMENT')
text.add_itxt('XML:com.adobe.xmp','SYNTHETIC-K2-XMP')
img.save(root/'k2-source.png',icc_profile=(root/'DisplayP3-v2-micro.icc').read_bytes(),exif=exif,pnginfo=text)
