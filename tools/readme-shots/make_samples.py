"""Makes the made-up sample files shown in the README screenshots.

    python3 tools/readme-shots/make_samples.py <out dir>

Writes a report PDF, a budget workbook, an email with an inline picture and an attachment, and
a generated landscape picture, then copies tiles.rs beside them. Nothing here is real data.
Needs Pillow, numpy, reportlab and openpyxl. Take the screenshots with dist/readme-shots.ps1.
"""
import shutil
import sys
from pathlib import Path

OUT = Path(sys.argv[1] if len(sys.argv) > 1 else "readme-samples")

def make_photo():
    import numpy as np
    from PIL import Image, ImageFilter
    rng=np.random.default_rng(7)
    W,H=3000,2000
    def noise1d(n,octaves,seed,base=0.004):
        r=np.random.default_rng(seed); x=np.arange(n); out=np.zeros(n)
        amp=1.0; f=base
        for o in range(octaves):
            pts=r.random(int(n*f)+3); xs=np.linspace(0,len(pts)-1,n)
            i=xs.astype(int); t=xs-i; t=t*t*(3-2*t)
            out+=amp*(pts[i]*(1-t)+pts[np.minimum(i+1,len(pts)-1)]*t)
            amp*=0.5; f*=2.1
        return out/out.max()
    y=np.linspace(0,1,H)[:,None]; x=np.linspace(0,1,W)[None,:]
    horizon=0.62
    # sky: deep blue top -> warm orange near horizon
    top=np.array([38,58,110]); mid=np.array([214,130,110]); low=np.array([252,196,120])
    t=np.clip(y/horizon,0,1)
    sky=np.where(t[...,None]<0.6, top+(mid-top)*(t[...,None]/0.6), mid+(low-mid)*((t[...,None]-0.6)/0.4))
    sky=np.broadcast_to(sky,(H,W,3)).astype(float).copy()
    # sun glow
    sx,sy=0.70,0.30
    d=np.sqrt(((x-sx)*1.5)**2+(y-sy)**2)
    sky+=np.clip(1-d/0.35,0,1)[...,None]**2*np.array([60,40,10])
    sky[d<0.03]=[255,236,190]
    img=sky
    # mountain layers
    layers=[(0.40,0.18,[110,90,120],11),(0.47,0.14,[80,70,100],12),(0.53,0.10,[52,52,78],13),(0.585,0.06,[34,40,58],14)]
    yy=np.arange(H)[:,None]
    for base,amp,col,seed in layers:
        ridge=(base+horizon*0-0.0)+amp*(noise1d(W,6,seed)-0.5)
        ridge=ridge*H
        mask=(yy>=ridge[None,:])&(yy<horizon*H)
        # haze toward sky colour near horizon
        img[mask]=img[mask]*0.25+np.array(col)*0.75
    # lake: reflect above-horizon region
    hz=int(horizon*H)
    refl=img[hz-1::-1][:H-hz].copy()
    refl=refl*0.72+np.array([20,30,55])*0.28
    # ripples
    rows=np.arange(H-hz)
    shift=(np.sin(rows*0.9)*3*(rows/(H-hz)+0.2)).astype(int)
    for r in range(H-hz):
        refl[r]=np.roll(refl[r],shift[r],axis=0)
    img[hz:]=refl
    # foreground shore
    shore=(0.86+0.05*(noise1d(W,5,21)-0.5))*H
    m=yy>=shore[None,:]
    img[m]=img[m]*0.15+np.array([22,26,20])*0.85
    # trees silhouettes on shore left
    for i in range(40):
        cx=rng.integers(0,int(W*0.35)); h=rng.integers(120,330); w=h*0.28
        base=shore[cx]
        for r in range(int(h)):
            hw=int(w*(r/h)); yrow=int(base-h+r)
            if 0<=yrow<H: img[yrow,max(0,cx-hw):cx+hw]=[18,22,18]
    img+=rng.normal(0,3,img.shape)
    im=Image.fromarray(np.clip(img,0,255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(1.2))
    im.save(OUT/'lake-at-dusk.jpg',quality=90)


def make_docs():
    import io
    from reportlab.lib.pagesizes import A4
    from reportlab.platypus import SimpleDocTemplate, Paragraph, Spacer, Table, TableStyle, Image as RLImage
    from reportlab.lib.styles import getSampleStyleSheet, ParagraphStyle
    from reportlab.lib import colors
    from reportlab.lib.units import mm
    from reportlab.graphics.shapes import Drawing, String
    from reportlab.graphics.charts.barcharts import VerticalBarChart
    ss=getSampleStyleSheet()
    teal=colors.HexColor('#1f6f78')
    h1=ParagraphStyle('h1',parent=ss['Title'],alignment=0,textColor=teal,fontSize=24,leading=28)
    h2=ParagraphStyle('h2',parent=ss['Heading2'],textColor=teal)
    body=ParagraphStyle('b',parent=ss['BodyText'],fontSize=10.5,leading=15)
    doc=SimpleDocTemplate(str(OUT/'Quarterly report.pdf'),pagesize=A4,leftMargin=20*mm,rightMargin=20*mm,topMargin=18*mm,title='Quarterly report',author='Harbour Lane Bakery')
    months=['Jul','Aug','Sep','Oct','Nov','Dec']
    sales=[18.2,19.6,21.4,23.9,26.1,31.8]; costs=[12.1,12.8,13.5,14.2,15.0,17.3]
    d=Drawing(170*mm,62*mm)
    c=VerticalBarChart(); c.x=10*mm;c.y=8*mm;c.width=150*mm;c.height=50*mm
    c.data=[sales,costs]; c.categoryAxis.categoryNames=months
    c.valueAxis.valueMin=0;c.valueAxis.valueMax=35;c.valueAxis.valueStep=5
    c.bars[0].fillColor=teal;c.bars[1].fillColor=colors.HexColor('#e8a24a')
    c.bars.strokeColor=None; c.groupSpacing=8
    d.add(c); c.categoryAxis.labels.fontName='Helvetica';c.valueAxis.labels.fontName='Helvetica';d.add(String(12*mm,59*mm,'Sales and costs, thousand £',fontName='Helvetica',fontSize=9,fillColor=colors.grey))
    rows=[['Shop','Sales','Costs','Margin'],['Harbour Lane','£58,400','£38,900','33%'],['Market Street','£41,200','£29,100','29%'],['Station kiosk','£21,400','£16,900','21%'],['Total','£121,000','£84,900','30%']]
    t=Table(rows,colWidths=[60*mm,35*mm,35*mm,30*mm])
    t.setStyle(TableStyle([('BACKGROUND',(0,0),(-1,0),teal),('TEXTCOLOR',(0,0),(-1,0),colors.white),('FONTNAME',(0,0),(-1,0),'Helvetica-Bold'),('FONTNAME',(0,-1),(-1,-1),'Helvetica-Bold'),('ALIGN',(1,0),(-1,-1),'RIGHT'),('ROWBACKGROUNDS',(0,1),(-1,-2),[colors.white,colors.HexColor('#eef5f6')]),('LINEABOVE',(0,-1),(-1,-1),0.8,teal),('TOPPADDING',(0,0),(-1,-1),5),('BOTTOMPADDING',(0,0),(-1,-1),5)]))
    story=[Paragraph('Quarterly report',h1),Paragraph('Harbour Lane Bakery &middot; July to December 2026',ParagraphStyle('s',parent=body,textColor=colors.grey,fontSize=12)),Spacer(1,8*mm),
    Paragraph('Summary',h2),Paragraph('Sales grew every month this half, ending December 75% above July. The new sourdough range and the station kiosk opening in October did most of the work, while costs rose more slowly than sales.',body),Spacer(1,4*mm),d,Spacer(1,4*mm),
    Paragraph('By shop',h2),t,Spacer(1,6*mm),Paragraph('Next quarter',h2),
    Paragraph('We plan to extend weekend hours at Market Street, trial a breakfast menu at the kiosk, and replace the second deck oven before Easter.',body)]
    doc.build(story)

    # spreadsheet
    from openpyxl import Workbook
    from openpyxl.styles import Font, PatternFill, Alignment, Border, Side
    wb=Workbook(); ws=wb.active; ws.title='Budget'
    ws['A1']='Household budget 2026'; ws['A1'].font=Font(size=16,bold=True,color='1F6F78'); ws.merge_cells('A1:H1')
    hdr=['Category','Jan','Feb','Mar','Apr','May','Jun','Total']
    ws.append([]); ws.append(hdr)
    fill=PatternFill('solid',fgColor='1F6F78')
    for c in ws[3]: c.font=Font(bold=True,color='FFFFFF'); c.fill=fill; c.alignment=Alignment(horizontal='center')
    import random; random.seed(3)
    cats=[('Rent',1200,0),('Groceries',420,60),('Electricity',95,25),('Gas',80,30),('Water',38,4),('Internet',35,0),('Phone',22,0),('Transport',140,40),('Insurance',65,0),('Eating out',120,50),('Clothes',60,45),('Gifts',30,40),('Savings',300,0),('Holidays',150,80)]
    stripe=PatternFill('solid',fgColor='EEF5F6')
    for i,(n,b,v) in enumerate(cats):
        vals=[round(b+random.uniform(-v,v)) for _ in range(6)]
        ws.append([n]+vals+[sum(vals)])
        r=ws.max_row
        for c in ws[r]:
            if i%2: c.fill=stripe
            if c.column>1: c.number_format='£#,##0'
        ws.cell(r,8).font=Font(bold=True)
    tot=['Total']+[sum(ws.cell(r,c).value for r in range(4,4+len(cats))) for c in range(2,9)]
    ws.append(tot); r=ws.max_row
    for c in ws[r]:
        c.font=Font(bold=True); c.border=Border(top=Side(style='medium',color='1F6F78'))
        if c.column>1: c.number_format='£#,##0'
    ws.column_dimensions['A'].width=16
    for col in 'BCDEFGH': ws.column_dimensions[col].width=10
    ws.freeze_panes='B4'
    ws2=wb.create_sheet('Notes'); ws2['A1']='Notes'; ws2['A2']='Electricity is on a fixed tariff until September.'
    wb.save(OUT/'Household budget.xlsx')


def make_mail():
    from email.message import EmailMessage
    from email.utils import make_msgid, format_datetime
    from datetime import datetime, timezone
    from PIL import Image
    import io
    im=Image.open(OUT/'lake-at-dusk.jpg'); im.thumbnail((560,400)); b=io.BytesIO(); im.save(b,'JPEG',quality=82)
    m=EmailMessage()
    m['From']='Alex Morgan <alex@example.com>'; m['To']='Design team <team@example.com>'
    m['Subject']='Team day at the lake, Friday 12 June'
    m['Date']=format_datetime(datetime(2026,5,28,9,14,tzinfo=timezone.utc))
    cid=make_msgid(domain='example.com')
    m.set_content("Hi all,\n\nFriday 12 June is our team day at the lake.\n")
    html=f"""<html><body style="font-family:Segoe UI,Arial,sans-serif;font-size:14px;color:#222">
    <p>Hi all,</p>
    <p>Friday 12 June is our team day out at the lake. Here's the plan:</p>
    <ul><li><b>9:30</b> coffee at the boathouse</li><li><b>11:00</b> kayaks or the shore walk, your pick</li><li><b>13:00</b> lunch on the terrace</li><li><b>16:00</b> back on the coach</li></ul>
    <p>This is the view from the terrace at about this time of year:</p>
    <p><img src="cid:{cid[1:-1]}" width="560"></p>
    <p>I've attached last quarter's report too, as we'll go through it briefly over lunch.
    Please reply by Wednesday if you have any food requirements.</p>
    <p>Thanks,<br>Alex</p></body></html>"""
    m.add_alternative(html,subtype='html')
    m.get_payload()[1].add_related(b.getvalue(),'image','jpeg',cid=cid,filename='terrace.jpg')
    m.add_attachment(open(OUT/'Quarterly report.pdf','rb').read(),'application','pdf',filename='Quarterly report.pdf')
    open(OUT/'Team day at the lake.eml','wb').write(bytes(m))


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    make_photo()
    make_docs()
    make_mail()
    shutil.copy(Path(__file__).with_name("tiles.rs"), OUT / "tiles.rs")
    print("samples in", OUT)
