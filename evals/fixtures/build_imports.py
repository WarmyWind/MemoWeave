"""Build real public-data derivatives and authored hostile import bytes.

The fixed manifest records every SHA and transformation; none of these files
assert real author participation in the fictional work scenarios.
"""
import ctypes as C
from datetime import datetime,timedelta,timezone
import hashlib
import io
import json
import re
from pathlib import Path
import struct
import uuid
import zipfile
import zlib
import av
from docx import Document
import numpy as np
from PIL import Image,ImageDraw,ImageFont
import pypdfium2 as pdf
import soundfile as sf
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'artifacts/import/fixtures'
NS=uuid.UUID('5893aa65-141c-4e64-8e5f-e83115d88139')
def uid(s):return str(uuid.uuid5(NS,s))
def digest(data):return hashlib.sha256(data).hexdigest()
def deterministic_pdf_ids(data):
 data=re.sub(rb'/(CreationDate|ModDate)\(D:\d{14}',lambda m:m.group()[:-14]+b'20260101000000',data)
 return re.sub(rb'/ID\s*\[\s*<[0-9A-Fa-f]+>\s*<[0-9A-Fa-f]+>\s*\]',lambda m:re.sub(rb'[0-9A-Fa-f](?=[0-9A-Fa-f>])',b'0',m.group()),data)
def deterministic_ogg_serial(data):
 # Ogg non-reflected CRC, polynomial 0x04c11db7, initial register zero.
 table=[]
 for i in range(256):
  value=i<<24
  for _ in range(8):value=((value<<1)^0x04c11db7 if value&0x80000000 else value<<1)&0xffffffff
  table.append(value)
 result=bytearray(data);at=0
 while at<len(result):
  assert result[at:at+4]==b'OggS';segments=result[at+26];length=27+segments+sum(result[at+27:at+27+segments]);page=bytearray(result[at:at+length]);page[14:18]=struct.pack('<I',13);page[22:26]=b'\0'*4;crc=0
  for byte in page:crc=((crc<<8)&0xffffffff)^table[(crc>>24)^byte]
  page[22:26]=struct.pack('<I',crc);result[at:at+length]=page;at+=length
 return bytes(result)
def zip_bytes(entries):
 target=io.BytesIO()
 with zipfile.ZipFile(target,'w',compression=zipfile.ZIP_DEFLATED) as archive:
  for name,data in sorted(entries.items()):
   info=zipfile.ZipInfo(name,date_time=(2026,1,1,0,0,0));info.compress_type=zipfile.ZIP_DEFLATED;archive.writestr(info,data)
 return target.getvalue()
def unpack(data):
 with zipfile.ZipFile(io.BytesIO(data)) as archive:return {name:archive.read(name) for name in archive.namelist()}
def docx(text,table=False,public_text=None):
 document=Document();document.add_paragraph(text)
 if public_text:document.add_paragraph(public_text)
 if table:
  cells=document.add_table(rows=2,cols=2)
  for i,row in enumerate([['项目','金额'],['灯塔','1200.50']]):
   for j,value in enumerate(row):cells.cell(i,j).text=value
 buffer=io.BytesIO();document.save(buffer);return zip_bytes(unpack(buffer.getvalue()))
def minimal_pdf(text,extra_catalog=b'',extra_objects=()):
 escaped=text.replace('\\','\\\\').replace('(','\\(').replace(')','\\)').encode('ascii')
 stream=b'BT /F1 12 Tf 40 700 Td ('+escaped+b') Tj ET'
 objects=[b'<< /Type /Catalog /Pages 2 0 R '+extra_catalog+b' >>',b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>',b'<< /Length '+str(len(stream)).encode()+b' >>\nstream\n'+stream+b'\nendstream',b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',*extra_objects]
 raw=b'%PDF-1.7\n';offsets=[0]
 for n,obj in enumerate(objects,1):offsets.append(len(raw));raw+=str(n).encode()+b' 0 obj\n'+obj+b'\nendobj\n'
 start=len(raw);raw+=b'xref\n0 '+str(len(objects)+1).encode()+b'\n0000000000 65535 f \n'+b''.join(f'{at:010d} 00000 n \n'.encode() for at in offsets[1:]);raw+=b'trailer\n<< /Size '+str(len(objects)+1).encode()+b' /Root 1 0 R >>\nstartxref\n'+str(start).encode()+b'\n%%EOF\n';return raw
def raster_pdf(image):
 buffer=io.BytesIO();image.convert('RGB').save(buffer,format='JPEG');jpeg=buffer.getvalue();w,h=image.size
 draw=b'q 520 0 0 360 40 380 cm /Im0 Do Q'
 objects=[b'<< /Type /Catalog /Pages 2 0 R >>',b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>',b'<< /Length '+str(len(draw)).encode()+b' >>\nstream\n'+draw+b'\nendstream',f'<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {len(jpeg)} >>\nstream\n'.encode()+jpeg+b'\nendstream']
 raw=b'%PDF-1.7\n';offsets=[0]
 for n,obj in enumerate(objects,1):offsets.append(len(raw));raw+=str(n).encode()+b' 0 obj\n'+obj+b'\nendobj\n'
 at=len(raw);raw+=b'xref\n0 6\n0000000000 65535 f \n'+b''.join(f'{n:010d} 00000 n \n'.encode() for n in offsets[1:])+b'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n'+str(at).encode()+b'\n%%EOF\n';return raw
def chinese_pdf(text):
 raw=pdf.raw;document=pdf.PdfDocument.new();font_data=Path('C:/Windows/Fonts/simhei.ttf').read_bytes();font_buffer=(C.c_ubyte*len(font_data)).from_buffer_copy(font_data)
 font=raw.FPDFText_LoadFont(document,font_buffer,len(font_data),raw.FPDF_FONT_TRUETYPE,True)
 if not font:raise RuntimeError('test_font_not_loaded')
 page=document.new_page(612,792);obj=raw.FPDFPageObj_CreateTextObj(document,font,16)
 encoded=C.create_string_buffer(text.encode('utf-16-le')+b'\0\0')
 assert raw.FPDFText_SetText(obj,C.cast(encoded,raw.FPDF_WIDESTRING))
 raw.FPDFPageObj_Transform(obj,1,0,0,1,40,700);raw.FPDFPage_InsertObject(page,obj);page.gen_content();buffer=io.BytesIO();document.save(buffer);page.close();document.close();raw.FPDFFont_Close(font)
 return deterministic_pdf_ids(buffer.getvalue())
def source_record(name,fmt,data,index,public_url):
 occurred=datetime(2026,9,25,2,tzinfo=timezone.utc)+timedelta(days=index%40);received=datetime(2026,11,13,2,tzinfo=timezone.utc)
 mark=lambda dt:{'utc':dt.isoformat(),'original_timezone':'Asia/Shanghai','uncertainty_ms':0}
 audio=fmt in ('wav','mp3','flac','ogg_opus');image=fmt in ('png','jpeg');kind='imported_audio' if audio else 'imported_image' if image else 'imported_document';channel='imported_audio' if audio else 'imported_image' if image else 'file'
 return {'schema_version':1,'source':{'device_id':uid('fixture-device'),'stream_id':uid(name),'sequence':1},'revision':{'entity_id':uid('entity-'+name),'revision_id':uid('revision-'+name),'number':1},'kind':kind,'resource':{'channel':channel,'id':'explicit-import-fixture:'+name},'display_name':name,'mime_type':{'txt':'text/plain','markdown':'text/markdown','docx':'application/vnd.openxmlformats-officedocument.wordprocessingml.document','pdf':'application/pdf','wav':'audio/wav','mp3':'audio/mpeg','flac':'audio/flac','ogg_opus':'audio/ogg','png':'image/png','jpeg':'image/jpeg'}[fmt],'content_sha256':digest(data),'content_bytes':len(data),'time':{'occurred':{'kind':'known','at':mark(occurred)},'captured_at':mark(occurred),'received_at':mark(received),'recorded_at':mark(received)},'provenance':{'public_source_url':public_url,'license':'MIT or CC-BY-4.0 as listed in fixture manifest; authored mutations/overlays explicitly separate.' if public_url else 'Authored local test bytes; installed font not redistributed','original_time':{'kind':'unknown','reason':'not_provided'},'simulation_override':{'kind':'known','at':mark(occurred)}},'purpose':'background','use_scope':{'kind':'long_term'},'availability':{'raw':{'state':'available'},'transcript':{'state':'unavailable','reason':'pending'},'excerpt':{'state':'unavailable','reason':'pending'},'image':{'state':'unavailable','reason':'pending'}},'processing':'received','lifecycle':'active','epochs':{'policy':1,'deletion':1}}
def main():
 OUT.mkdir(parents=True,exist_ok=True);rows=[]
 provenance=json.loads((ROOT/'artifacts/screen/fixture-provenance.json').read_text(encoding='utf8'))['public_source'];public=(ROOT/'data/public/raw'/provenance['relative_path']).read_bytes();assert digest(public)==provenance['sha256']
 fleurs=json.loads((ROOT/'evals/fixtures/public/fleurs.lock.json').read_text(encoding='utf8'));audio_url=f"https://huggingface.co/datasets/{fleurs['repo']}/blob/{fleurs['revision']}/{fleurs['filename']}"
 text='仿真预算核对：王铭，金额1200.50元，交期未知。';word=docx(text,public_text=public.decode('utf8'));word_table=docx(text,True,public.decode('utf8'))
 def add(name,fmt,data,expected,origin='authored',**truth):
  suffix={'markdown':'md','ogg_opus':'ogg'}.get(fmt,fmt);path=OUT/(name+'.'+suffix);path.write_bytes(data)
  public_url=audio_url if origin=='public_audio_derivative' else provenance['url'] if origin in ('public_document','public_document_derivative','actual_public_capture') else None
  rows.append({'id':name,'format':fmt,'path':path.relative_to(ROOT).as_posix(),'sha256':digest(data),'expected':expected,'origin':origin,'truth':truth,'source_record':source_record(name,fmt,data,len(rows),public_url)})
 add('txt_public','txt',public,'success',origin='public_document',contains='FancyZones');add('md_public','markdown',public,'success',origin='public_document',contains='FancyZones')
 add('docx_chinese','docx',word,'success',origin='public_document_derivative',paragraph_zero=text);add('docx_table','docx',word_table,'success',origin='public_document_derivative',cell_text='1200.50',cell=[0,1,1])
 add('pdf_text','pdf',minimal_pdf('Public FancyZones work specification'),'success',page_one_contains='FancyZones')
 add('pdf_chinese','pdf',chinese_pdf(text),'success',page_one_contains='1200.50')
 selection=json.loads((ROOT/'artifacts/speech/asr-selection.json').read_text(encoding='utf8'))['samples'];spoken=next(r for r in selection if r['corpus'].startswith('FLEURS') and r['audio_seconds']>12);wav_path=ROOT/spoken['audio_path'];assert digest(wav_path.read_bytes())==spoken['audio_sha256'];audio,sr=sf.read(wav_path,dtype='float32');assert sr==16000
 for fmt,subtype in [('wav','PCM_16'),('flac','PCM_16')]:
  buffer=io.BytesIO();sf.write(buffer,audio,16000,format=fmt.upper(),subtype=subtype);add('audio_'+fmt,fmt,buffer.getvalue(),'success',origin='public_audio_derivative',duration_seconds=len(audio)/16000,corpus_id=spoken['id'])
 for fmt,codec,container_format,rate in [('mp3','libmp3lame','mp3',16000),('ogg_opus','libopus','ogg',48000)]:
  buffer=io.BytesIO()
  with av.open(buffer,'w',format=container_format,options={'serial_offset':'13'} if fmt=='ogg_opus' else {}) as container:
   stream=container.add_stream(codec,rate=rate);stream.layout='mono'
   frame=av.AudioFrame.from_ndarray(audio.reshape(1,-1),format='fltp',layout='mono');frame.sample_rate=16000
   for packet in stream.encode(frame):container.mux(packet)
   for packet in stream.encode(None):container.mux(packet)
  encoded=deterministic_ogg_serial(buffer.getvalue()) if fmt=='ogg_opus' else buffer.getvalue()
  add('audio_'+fmt,fmt,encoded,'success',origin='public_audio_derivative',duration_seconds=len(audio)/16000,corpus_id=spoken['id'])
 image=Image.new('RGB',(900,180),'white');draw=ImageDraw.Draw(image);draw.text((20,40),text,font=ImageFont.truetype('C:/Windows/Fonts/msyh.ttc',28),fill='black')
 for fmt in ('png','jpeg'):
  buffer=io.BytesIO();image.save(buffer,format=fmt.upper());add('image_'+fmt,fmt,buffer.getvalue(),'success',image_width=900,image_height=180,contains='1200.50')
 add('actual_public_screen_png','png',(ROOT/'artifacts/screen/writer-foreground.png').read_bytes(),'success',origin='actual_public_capture',contains='MVP_VISIBLE_BUDGET_20261113')
 add('txt_bad_utf8','txt',b'\xff\xfe\x00corrupt','rejected');add('docx_truncated','docx',word[:100],'rejected')
 entries=unpack(word);add('docx_path','docx',zip_bytes({**entries,'../outside-canary.txt':b'never extracted'}),'rejected',no_escape_file=True)
 add('docx_bomb','docx',zip_bytes({**entries,'word/bomb.xml':b'0'*(34<<20)}),'rejected')
 add('docx_macro','docx',zip_bytes({**entries,'word/vbaProject.bin':b'authored inert macro marker'}),'rejected')
 hostile_xml=b'<!DOCTYPE x [<!ENTITY e SYSTEM "file:///C:/memoweave-forbidden-canary">]><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>&e;</w:t></w:r></w:p></w:body></w:document>'
 add('docx_entity','docx',zip_bytes({**entries,'word/document.xml':hostile_xml}),'rejected')
 rel=b'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId999" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" TargetMode="External" Target="http://127.0.0.1:38941/never-fetch"/></Relationships>'
 add('docx_external','docx',zip_bytes({**entries,'word/_rels/document.xml.rels':rel}),'partial',contains=text)
 add('pdf_js','pdf',minimal_pdf('JavaScript must not execute',b'/OpenAction 6 0 R',[b"<< /S /JavaScript /JS (app.launchURL\('http://127.0.0.1:38941/never-fetch'\)) >>"]),'success',no_external_request=True)
 add('pdf_xfa','pdf',minimal_pdf('XFA unsupported',b'/AcroForm << /XFA 6 0 R >>',[b'<< /Length 0 >>\nstream\n\nendstream']),'partial')
 add('pdf_scanned','pdf',raster_pdf(Image.open(ROOT/'artifacts/screen/writer-foreground.png')),'partial',origin='actual_public_capture',text_absent=True,rasterized_capture=True)
 add('wav_truncated','wav',(OUT/'audio_wav.wav').read_bytes()[:44],'rejected')
 declared=bytearray((OUT/'audio_wav.wav').read_bytes()[:44]);declared[40:44]=struct.pack('<I',16000*2*8000);add('audio_duration_declared','wav',bytes(declared)+b'\0'*32000,'rejected',declared_duration_over_limit=True)
 def chunk(tag,data):return struct.pack('>I',len(data))+tag+data+struct.pack('>I',zlib.crc32(tag+data)&0xffffffff)
 huge=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',16000,16000,8,2,0,0,0))+chunk(b'IEND',b'');add('image_huge','png',huge,'rejected')
 add('same_bytes_renamed','txt',public,'success',origin='public_document',same_bytes_as='txt_public',business_dedup_status='ING-003 pending')
 manifest={'schema_version':1,'selection_version':'import-v1','public_document':provenance,'public_audio':{k:v for k,v in spoken.items() if k not in ('text','reference','truth')},'adaptation':'Public Microsoft work text and FLEURS audio; Chinese overlays and hostile byte containers are authored test derivatives. No real author participation in fictional work. PDF font is an installed system font used only in ignored local fixtures.','samples':rows}
 (ROOT/'artifacts/import/fixtures.json').write_text(json.dumps(manifest,ensure_ascii=False,indent=2)+'\n',encoding='utf8');print(json.dumps({'byte_fixtures':len(rows),'formats':sorted({r['format'] for r in rows})}))
if __name__=='__main__':main()
