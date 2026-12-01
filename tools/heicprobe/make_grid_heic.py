# Writes an iPhone-style HEIC (a grid of 512 px HEVC tiles) for testing: python make_grid_heic.py out.heic 4032 3024
# Needs: pip install pillow-heif numpy
import struct, io, sys, numpy as np, pillow_heif
from PIL import Image
pillow_heif.register_heif_opener()
W,H,T = int(sys.argv[2]),int(sys.argv[3]),512
rng=np.random.default_rng(1)
y,x=np.mgrid[0:H,0:W]
img=np.stack([(x*255//W),(y*255//H),((x+y)*255//(W+H))],-1).astype(np.float32)
img+= 40*np.sin(x/37.0)[...,None]*np.cos(y/53.0)[...,None]
img+= rng.normal(0,6,img.shape)
img=np.clip(img,0,255).astype(np.uint8)
Image.fromarray(img).save(sys.argv[1]+'.ref.png')
def boxes(b):
    i=0
    while i+8<=len(b):
        s,=struct.unpack('>I',b[i:i+4]); t=b[i+4:i+8]; yield t,b[i+8:i+s],i+8; i+=s
def tile(arr):
    buf=io.BytesIO(); Image.fromarray(arr).save(buf,format='HEIF',quality=85,chroma=420); d=buf.getvalue()
    meta=[b for t,b,_ in boxes(d) if t==b'meta'][0][4:]
    hvcc=None; loc=None
    for t,b,_ in boxes(meta):
        if t==b'iprp':
            for t2,b2,_ in boxes(b):
                if t2==b'ipco':
                    for t3,b3,_ in boxes(b2):
                        if t3==b'hvcC': hvcc=b3
        if t==b'iloc':
            ver=b[0]; os_=b[4]>>4; ls=b[4]&15; bs=b[5]>>4; ix=b[5]&15 if ver else 0
            i=6; n=struct.unpack('>H',b[i:i+2])[0]; i+=2
            assert n==1
            i+=2; i+= 2 if ver else 0; i+=2
            base=int.from_bytes(b[i:i+bs],'big'); i+=bs
            ec=struct.unpack('>H',b[i:i+2])[0]; i+=2; assert ec==1
            i+=ix; off=int.from_bytes(b[i:i+os_],'big'); i+=os_; ln=int.from_bytes(b[i:i+ls],'big')
            loc=(base+off,ln)
    return hvcc, d[loc[0]:loc[0]+loc[1]]
rows,cols=(H+T-1)//T,(W+T-1)//T
pad=np.zeros((rows*T,cols*T,3),np.uint8); pad[:H,:W]=img
tiles=[tile(pad[r*T:(r+1)*T,c*T:(c+1)*T]) for r in range(rows) for c in range(cols)]
def bx(t,b): return struct.pack('>I',len(b)+8)+t+b
def fb(t,v,f,b): return bx(t,bytes([v])+f.to_bytes(3,'big')+b)
n=len(tiles); gid=n+1
infes=b''.join(fb(b'infe',2,0,struct.pack('>HH',i+1,0)+b'hvc1'+b'\0') for i in range(n))+fb(b'infe',2,0,struct.pack('>HH',gid,0)+b'grid'+b'\0')
iinf=fb(b'iinf',0,0,struct.pack('>H',n+1)+infes)
pitm=fb(b'pitm',0,0,struct.pack('>H',gid))
props=[bx(b'hvcC',h) for h,_ in tiles]+[fb(b'ispe',0,0,struct.pack('>II',T,T)), fb(b'ispe',0,0,struct.pack('>II',W,H)), bx(b'colr',b'nclx'+struct.pack('>HHHB',1,13,6,0x80))]
ispeT=n+1; ispeG=n+2; colr=n+3
ipco=bx(b'ipco',b''.join(props))
assoc=b''.join(struct.pack('>HB',i+1,3)+struct.pack('>HHH',0x8000|(i+1),ispeT,colr) for i in range(n))+struct.pack('>HB',gid,2)+struct.pack('>HH',ispeG,colr)
ipma=fb(b'ipma',0,1,struct.pack('>I',n+1)+assoc)
iprp=bx(b'iprp',ipco+ipma)
iref=fb(b'iref',0,0,bx(b'dimg',struct.pack('>HH',gid,n)+b''.join(struct.pack('>H',i+1) for i in range(n))))
grid=bytes([0,0,rows-1,cols-1])+struct.pack('>HH',W,H)
idat=bx(b'idat',grid)
hdlr=fb(b'hdlr',0,0,b'\0'*4+b'pict'+b'\0'*12+b'\0')
ftyp=bx(b'ftyp',b'heic'+b'\0\0\0\0'+b'mif1heic')
def build(mdat_off):
    e=b''; off=mdat_off
    for i,(_,d) in enumerate(tiles):
        e+=struct.pack('>HHHHII',i+1,0,0,1,off,len(d)); off+=len(d)
    e+=struct.pack('>HHHHII',gid,1,0,1,0,len(grid))
    iloc=fb(b'iloc',1,0,bytes([0x44,0x00])+struct.pack('>H',n+1)+e)
    return fb(b'meta',0,0,hdlr+pitm+iinf+iprp+iref+idat+iloc)
meta=build(0); mdat_data=b''.join(d for _,d in tiles)
meta=build(len(ftyp)+len(meta)+8)
open(sys.argv[1],'wb').write(ftyp+meta+bx(b'mdat',mdat_data))
print(rows,cols,n)
