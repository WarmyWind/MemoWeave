"""Rasterize the existing geometric V5 brand mark as a Windows application icon."""
from pathlib import Path
from PIL import Image,ImageDraw
root=Path(__file__).resolve().parents[2]
im=Image.new('RGBA',(256,256),(228,234,242,255)); d=ImageDraw.Draw(im)
for a,b in [((7,2),(29,24)),((2,7),(24,29)),((2,17),(15,30)),((17,2),(30,15)),((25,2),(3,24)),((30,7),(8,29)),((30,17),(17,30)),((15,2),(2,15))]:
    d.line(tuple(int(24+c*6.5) for p in (a,b) for c in p),fill=(47,82,120,255),width=18)
p=root/'apps/windows/src-tauri/icons';p.mkdir(parents=True,exist_ok=True)
im.save(p/'icon.png');im.save(p/'icon.ico',sizes=[(16,16),(32,32),(48,48),(64,64),(128,128),(256,256)])
print('V5 geometric brand icon generated')
