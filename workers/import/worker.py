"""Untrusted byte parsing in a dedicated no-network AppContainer, never Core.

No extraction to disk, caller paths, macros, external XML resolution, PDF forms,
JavaScript actions, provider selection or application database access.
"""
from __future__ import annotations
import argparse
import base64
import io
import json
import os
from pathlib import Path,PurePosixPath
import sys
import time
import zipfile

def emit(value):
 raw=json.dumps(value,ensure_ascii=False,allow_nan=False,separators=(',',':')).encode('utf8')
 if len(raw)>6<<20:raise ValueError('result_line_limit')
 sys.stdout.buffer.write(raw+b'\n');sys.stdout.buffer.flush()
def unit(kind,text,**index):return {'unit':{'kind':kind,**index},'text':text,'audio_range':None}
def gap(reason='unsupported',unit=None,code=None,detail=None):
 out={'unit':unit,'audio_range':None,'reason':reason}
 if code:out['code']=code
 if detail:out['detail']=detail
 return out
def text_units(data):
 text=None
 if data.startswith((b'\xff\xfe',b'\xfe\xff')):
  try:
   text=data.decode('utf-16',errors='strict')
  except UnicodeDecodeError:
   text=None
 if text is None:
  try:
   text=data.decode('utf-8-sig',errors='strict')
  except UnicodeDecodeError:
   text=data.decode('gb18030',errors='strict')
 if '\x00' in text:raise ValueError('binary_not_text')
 return [unit('text',text)],[]
def _is_forbidden_zip_member(name):
 low=name.lower();parts=PurePosixPath(low).parts
 if 'vbaproject' in low or 'activex' in parts or 'embeddings' in parts:return True
 if low.endswith(('.vba','.exe','.dll','.js')):return True
 if low.endswith('.bin'):return not (len(parts)>=3 and parts[-2]=='printersettings')
 return False
def _read_zip_member_bounded(archive,info_or_name,remaining_budget,ratio):
 import copy
 info=info_or_name if isinstance(info_or_name,zipfile.ZipInfo) else archive.getinfo(info_or_name)
 if remaining_budget<0:raise ValueError('docx_expansion_limit')
 if info.compress_type not in (zipfile.ZIP_STORED,zipfile.ZIP_DEFLATED):raise ValueError('docx_unsafe_member')
 limit=min(remaining_budget,max(1,info.compress_size)*ratio)
 if info.compress_type==zipfile.ZIP_STORED and info.compress_size>limit:raise ValueError('docx_expansion_limit')
 probe=copy.copy(info)
 probe.file_size=limit+2
 chunks=[];actual=0
 with archive.open(probe,'r') as fp:
  while True:
   chunk=fp.read(min(65536,limit-actual+1))
   if not chunk:break
   actual+=len(chunk)
   if actual>limit:raise ValueError('docx_expansion_limit')
   chunks.append(chunk)
 return b''.join(chunks),remaining_budget-actual
def _safe_zip_xml(archive,limits,required_parts,active_code):
 infos=archive.infolist();names=set();expanded=0
 if len(infos)>limits['docx_entries']:raise ValueError('docx_entry_limit')
 for item in infos:
  name=item.filename;parts=PurePosixPath(name).parts;expanded+=item.file_size
  if name in names or '\\' in name or name.startswith('/') or ':' in name or '..' in parts or item.flag_bits&1 or (item.external_attr>>16)&0o170000==0o120000:raise ValueError('docx_unsafe_member')
  names.add(name)
  if item.file_size>limits['expanded_docx_bytes'] or expanded>limits['expanded_docx_bytes'] or item.file_size>max(1,item.compress_size)*limits['docx_expansion_ratio']:raise ValueError('docx_expansion_limit')
 if not required_parts.issubset(names) or '[Content_Types].xml' not in names:raise ValueError(active_code[0])
 if any(_is_forbidden_zip_member(n) for n in names):raise ValueError(active_code[1])
 return infos,names
def _parse_xml_bytes(xml_bytes,parser):
 if b'<!DOCTYPE' in xml_bytes or b'<!ENTITY' in xml_bytes:raise ValueError('xml_dtd_forbidden')
 from lxml import etree as E
 return E.fromstring(xml_bytes,parser)
def _natural_sort_key(text):
 import re
 return [int(p) if p.isdigit() else p for p in re.split(r'([0-9]+)',text)]
def xlsx_units(data,limits):
 from lxml import etree as E
 with zipfile.ZipFile(io.BytesIO(data)) as archive:
  infos,names=_safe_zip_xml(archive,limits,{'xl/workbook.xml'},('xlsx_required_parts','docx_active_content'))
  parser=E.XMLParser(resolve_entities=False,no_network=True,load_dtd=False,huge_tree=False)
  budget=limits['expanded_docx_bytes'];ratio=limits['docx_expansion_ratio']
  shared=[]
  if 'xl/sharedStrings.xml' in names:
   raw_xml,budget=_read_zip_member_bounded(archive,'xl/sharedStrings.xml',budget,ratio)
   root=_parse_xml_bytes(raw_xml,parser)
   for si in root:
    if si.tag.endswith('}si') or si.tag=='si':
     shared.append(''.join(t.text or '' for t in si.iter() if t.tag.endswith('}t') or t.tag=='t'))
  sheet_names=[]
  raw_wb,budget=_read_zip_member_bounded(archive,'xl/workbook.xml',budget,ratio)
  wb=_parse_xml_bytes(raw_wb,parser)
  for el in wb.iter():
   if el.tag.endswith('}sheet') or el.tag=='sheet':
    if el.get('name'):sheet_names.append(el.get('name'))
  sheets=sorted([n for n in names if n.startswith('xl/worksheets/sheet') and n.endswith('.xml')],key=_natural_sort_key)
  if not sheets:raise ValueError('xlsx_required_parts')
  max_bytes=limits['text_utf8_bytes']-4096
  parts=[];used=0;gaps=[]
  for idx,sheet_path in enumerate(sheets):
   raw_sheet,budget=_read_zip_member_bounded(archive,sheet_path,budget,ratio)
   root=_parse_xml_bytes(raw_sheet,parser)
   title=sheet_names[idx] if idx<len(sheet_names) else Path(sheet_path).stem
   lines=[f'## 工作表: {title}']
   for row in root.iter():
    if not (row.tag.endswith('}row') or row.tag=='row'):continue
    cells=[]
    for c in row:
     if not (c.tag.endswith('}c') or c.tag=='c'):continue
     ctype=c.get('t','');val=''
     if ctype=='inlineStr':
      val=''.join(t.text or '' for t in c.iter() if t.tag.endswith('}t') or t.tag=='t')
     else:
      vnode=next((ch for ch in c if ch.tag.endswith('}v') or ch.tag=='v'),None)
      if vnode is not None and vnode.text is not None:
       raw_v=vnode.text
       if ctype=='s' and raw_v.isdigit() and int(raw_v)<len(shared):val=shared[int(raw_v)]
       else:val=raw_v
     val=val.replace('\r',' ').replace('\n',' ').strip()
     if val:cells.append(val)
    if cells:lines.append(' | '.join(cells))
   section='\n'.join(lines)
   sec_bytes=len(section.encode('utf8'))
   if used+sec_bytes>max_bytes:
    if used==0 and max_bytes>0:
     clipped=section.encode('utf8')[:max_bytes].decode('utf8',errors='ignore').rstrip()
     if clipped:parts.append(clipped);used+=len(clipped.encode('utf8'))
    gaps.append(gap('unsupported',code='truncated_size_limit',detail=f'第 {idx+1} 个工作表起超出单文件长度上限'))
    break
   parts.append(section);used+=sec_bytes+2
  combined='\n\n'.join(parts)
  return ([unit('text',combined)] if combined.strip() else []),gaps
def pptx_units(data,limits):
 from lxml import etree as E
 with zipfile.ZipFile(io.BytesIO(data)) as archive:
  infos,names=_safe_zip_xml(archive,limits,{'ppt/presentation.xml'},('pptx_required_parts','docx_active_content'))
  parser=E.XMLParser(resolve_entities=False,no_network=True,load_dtd=False,huge_tree=False)
  budget=limits['expanded_docx_bytes'];ratio=limits['docx_expansion_ratio']
  raw_pres,budget=_read_zip_member_bounded(archive,'ppt/presentation.xml',budget,ratio)
  _parse_xml_bytes(raw_pres,parser)
  slides=sorted([n for n in names if n.startswith('ppt/slides/slide') and n.endswith('.xml')],key=_natural_sort_key)
  if not slides:raise ValueError('pptx_required_parts')
  max_bytes=limits['text_utf8_bytes']-4096
  parts=[];used=0;gaps=[]
  for idx,slide_path in enumerate(slides,1):
   raw_slide,budget=_read_zip_member_bounded(archive,slide_path,budget,ratio)
   root=_parse_xml_bytes(raw_slide,parser)
   texts=[t.text.strip() for t in root.iter() if (t.tag.endswith('}t') or t.tag=='t') and t.text and t.text.strip()]
   if not texts:continue
   section=f'## 幻灯片 {idx}\n'+'\n'.join(texts)
   sec_bytes=len(section.encode('utf8'))
   if used+sec_bytes>max_bytes:
    if used==0 and max_bytes>0:
     clipped=section.encode('utf8')[:max_bytes].decode('utf8',errors='ignore').rstrip()
     if clipped:parts.append(clipped);used+=len(clipped.encode('utf8'))
    gaps.append(gap('unsupported',code='truncated_size_limit',detail=f'第 {idx} 页幻灯片起超出单文件长度上限'))
    break
   parts.append(section);used+=sec_bytes+2
  combined='\n\n'.join(parts)
  return ([unit('text',combined)] if combined.strip() else []),gaps
def docx_units(data,limits):
 from lxml import etree as E
 with zipfile.ZipFile(io.BytesIO(data)) as archive:
  infos,names=_safe_zip_xml(archive,limits,{'word/document.xml'},('docx_required_parts','docx_active_content'))
  parser=E.XMLParser(resolve_entities=False,no_network=True,load_dtd=False,huge_tree=False)
  budget=limits['expanded_docx_bytes'];ratio=limits['docx_expansion_ratio']
  gaps=[];doc_root=None
  for info in infos:
   if not info.filename.endswith(('.xml','.rels')):continue
   xml,budget=_read_zip_member_bounded(archive,info,budget,ratio)
   parsed=_parse_xml_bytes(xml,parser)
   if info.filename=='word/document.xml':
    doc_root=parsed
   elif info.filename.endswith('.rels'):
    ext_count=sum(1 for e in parsed if e.get('TargetMode','').lower()=='external')
    if ext_count:gaps.append(gap('unsupported',code='docx_external_link',detail=f'含 {ext_count} 处外部超链接'))
   elif info.filename.startswith(('word/header','word/footer','word/footnote','word/endnote')):
    part_label='页眉' if info.filename.startswith('word/header') else '页脚' if info.filename.startswith('word/footer') else '脚注' if info.filename.startswith('word/footnote') else '尾注'
    gaps.append(gap('unsupported',code='docx_header_footer',detail=part_label))
  if doc_root is None:raise ValueError('docx_required_parts')
  ns={'w':'http://schemas.openxmlformats.org/wordprocessingml/2006/main'};body=doc_root.find('w:body',ns)
  if body is None:raise ValueError('docx_body_missing')
  w_ns='{'+ns['w']+'}'
  def text(node):return ''.join(e.text or '' for e in node.iter(w_ns+'t'))
  def iter_blocks(node,depth=0):
   if depth>64:return
   for ch in node:
    if ch.tag==w_ns+'sdt':
     content=ch.find(w_ns+'sdtContent')
     if content is not None:
      yield from iter_blocks(content,depth+1)
    else:
     yield ch
  units=[];paragraph=0;table=0
  for child in iter_blocks(body):
   if child.tag==w_ns+'p':units.append(unit('docx_paragraph',text(child),paragraph_zero_based=paragraph));paragraph+=1
   elif child.tag==w_ns+'tbl':
    complex_table=False
    for r,row in enumerate(el for el in iter_blocks(child) if el.tag==w_ns+'tr'):
     for c,cell in enumerate(el for el in iter_blocks(row) if el.tag==w_ns+'tc'):
      units.append(unit('docx_cell',text(cell),table_zero_based=table,row_zero_based=r,column_zero_based=c))
      if not complex_table and (cell.find('.//w:tbl',ns) is not None or cell.find('.//w:vMerge',ns) is not None or cell.find('.//w:gridSpan',ns) is not None):complex_table=True
    if complex_table:gaps.append(gap('unsupported',code='docx_complex_table',detail=f'第 {table+1} 个表格'))
    table+=1
  has_vanish=doc_root.find('.//w:vanish',ns) is not None
  has_del=doc_root.find('.//w:del',ns) is not None
  if has_vanish or has_del:
   desc='、'.join(p for p,flag in (('修订删除',has_del),('隐藏文本',has_vanish)) if flag)
   gaps.append(gap('unsupported',code='docx_hidden_or_deleted',detail=desc))
  return units,gaps
def pdf_units(data,limits):
 try:
  import pypdfium2 as pdf
  from pypdfium2.version import PDFIUM_INFO
 except (ImportError,OSError):
  raise ValueError('pdf_parser_unavailable')
 if set(PDFIUM_INFO.flags)&{'V8','XFA'}:raise ValueError('unsafe_pdfium_features')
 units=[];gaps=[]
 with pdf.PdfDocument(data) as document:
  if len(document)>limits['pdf_pages']:raise ValueError('pdf_page_limit')
  if document.get_formtype() in (pdf.raw.FORMTYPE_XFA_FULL,pdf.raw.FORMTYPE_XFA_FOREGROUND) or b'/XFA' in data:gaps.append(gap('unsupported',code='pdf_xfa_form'))
  for i in range(len(document)):
   page=document[i];textpage=None
   try:
    textpage=page.get_textpage();text=textpage.get_text_range()
   finally:
    if textpage is not None:textpage.close()
    page.close()
   if text.strip():units.append(unit('pdf_page',text,page_one_based=i+1))
   else:gaps.append(gap('unsupported',{'kind':'pdf_page','page_one_based':i+1},code='scanned_or_blank_pdf_page',detail=f'第 {i+1} 页'))
 return units,gaps
def image_layout(data,limits):
 from PIL import Image
 Image.MAX_IMAGE_PIXELS=limits['image_pixels']
 with Image.open(io.BytesIO(data)) as image:
  if image.format not in ('PNG','JPEG') or getattr(image,'n_frames',1)!=1:raise ValueError('image_format_unsupported')
  w,h=image.size
  if w*h>limits['image_pixels'] or min(w,h)<=0:raise ValueError('image_pixel_limit')
  orientation=int(image.getexif().get(274,1));image.load()
  return {'width':w,'height':h},orientation
def audio_parts(data,fmt,limits,base):
 import av
 import numpy as np
 import wave
 declared_samples=None
 if fmt=='wav':
  try:
   with wave.open(io.BytesIO(data)) as wav:
    duration=wav.getnframes()/wav.getframerate();declared_samples=round(duration*16000)
    if duration>limits['audio_duration_seconds']:raise ValueError('audio_duration_limit')
  except (wave.Error,EOFError):pass # Native decoder supports additional standard WAV encodings.
 mapping={'wav':'wav','mp3':'mp3','flac':'flac','ogg_opus':'ogg'}
 # Format is fixed from the allowed enum, not auto-detected as concat/playlist.
 with av.open(io.BytesIO(data),mode='r',format=mapping[fmt],options={'protocol_whitelist':'pipe,file'}) as container:
  streams=[s for s in container.streams if s.type=='audio']
  if len(streams)!=1:raise ValueError('one_audio_stream_required')
  stream=streams[0];stream.thread_type='SLICE';stream.codec_context.thread_count=4
  stream.codec_context.options={'err_detect':'explode'}
  if stream.duration is not None and stream.time_base is not None and float(stream.duration*stream.time_base)>limits['audio_duration_seconds']:raise ValueError('audio_duration_limit')
  if fmt=='ogg_opus' and stream.codec_context.name!='opus':raise ValueError('ogg_codec_not_opus')
  resampler=av.AudioResampler(format='fltp',layout='mono',rate=16000)
  part=bytearray();position=0
  def append(frame):
   nonlocal position,part
   samples=frame.to_ndarray().reshape(-1).astype('<f4',copy=False)
   if not np.isfinite(samples).all() or (len(samples) and np.max(np.abs(samples))>2):raise ValueError('audio_sample_invalid')
   part.extend(samples.tobytes())
   if position+len(part)//4>limits['audio_duration_seconds']*16000:raise ValueError('audio_duration_limit')
   while len(part)>=limits['audio_part_samples']*4:
    n=limits['audio_part_samples'];raw=bytes(part[:n*4]);del part[:n*4]
    emit({**base,'type':'audio_part','start_sample':position,'end_sample':position+n,'pcm_f32_base64':base64.b64encode(raw).decode('ascii')});position+=n
  for frame in container.decode(stream):
   for converted in resampler.resample(frame):append(converted)
  for converted in resampler.resample(None):append(converted)
  if part:
   n=len(part)//4;emit({**base,'type':'audio_part','start_sample':position,'end_sample':position+n,'pcm_f32_base64':base64.b64encode(part).decode('ascii')});position+=n
  if position==0:raise ValueError('empty_audio')
  if declared_samples is not None and abs(position-declared_samples)>2:raise ValueError('audio_truncated')
  return {'samples_per_channel':position,'sample_rate':16000,'channels':1}
def main():
 parser=argparse.ArgumentParser();parser.add_argument('--site-packages',required=True);parser.add_argument('--limits',required=True);args=parser.parse_args();sys.path.insert(0,args.site_packages)
 limits=json.loads(Path(args.limits).read_text(encoding='utf8'))
 pdf_disabled=[]
 pdf_available=False
 try:
  from pypdfium2.version import PDFIUM_INFO
  if set(PDFIUM_INFO.flags)&{'V8','XFA'}:raise ValueError('unsafe_pdfium_build')
  pdf_disabled=['V8','XFA']
  pdf_available=True
 except (ImportError,OSError):
  pdf_available=False
 emit({'type':'ready','protocol_version':1,'pdfium_disabled_features':pdf_disabled,'pdf_available':pdf_available,'isolation':'windows_appcontainer_imports','process_id':os.getpid()})
 raw=sys.stdin.buffer.readline(limits['request_json_bytes']+1)
 if len(raw)>limits['request_json_bytes']:raise ValueError('request_limit')
 request=json.loads(raw);base={k:request[k] for k in ('operation_id','source','input_revision','epochs','use_scope')};started=time.perf_counter()
 try:
  if request['protocol_version']!=1 or set(request)!={'protocol_version','operation_id','source','input_revision','epochs','use_scope','format','bytes_base64'}:raise ValueError('request_shape')
  fmt=request['format'];bound=limits['text_bytes'] if fmt in ('txt','markdown') else limits['document_bytes'] if fmt in ('docx','pdf','xlsx','pptx') else limits['image_bytes'] if fmt in ('png','jpeg') else limits['audio_bytes'] if fmt in ('wav','mp3','flac','ogg_opus') else 0
  if not bound or len(request['bytes_base64'])>(bound+2)//3*4:raise ValueError('format_or_size_limit')
  data=base64.b64decode(request['bytes_base64'],validate=True)
  if not data or len(data)>bound:raise ValueError('source_byte_limit')
  units=[];gaps=[];audio=None;image=None;metadata={};stage=fmt
  if fmt in ('txt','markdown'):units,gaps=text_units(data)
  elif fmt=='docx':units,gaps=docx_units(data,limits)
  elif fmt=='pdf':units,gaps=pdf_units(data,limits)
  elif fmt=='xlsx':units,gaps=xlsx_units(data,limits)
  elif fmt=='pptx':units,gaps=pptx_units(data,limits)
  elif fmt in ('png','jpeg'):image,orientation=image_layout(data,limits);metadata={'exif_orientation':orientation,'coordinates':'encoded_image_pixels'};gaps=[gap('pending',code='ocr_partial',detail='等待本机 OCR 识别')]
  else:audio=audio_parts(data,fmt,limits,base);gaps=[gap('pending',code='audio_transcription_pending',detail='等待本机语音转写')]
  if len(units)>limits['text_units'] or sum(len(u['text'].encode('utf8')) for u in units)>limits['text_utf8_bytes']:raise ValueError('parsed_text_limit')
  emit({**base,'type':'result','units':units,'gaps':gaps,'audio_layout':audio,'image_layout':image,'metadata':metadata,'processing_ms':round((time.perf_counter()-started)*1000),'semantic_adoption':'unreviewed'})
 except Exception as error:
  # Fixed error codes only; native/parser diagnostics never expose source text.
  code=_classify_parse_error(error)
  emit({**base,'type':'error','code':code,'stage':request.get('format') if isinstance(request,dict) else 'request','processing_ms':round((time.perf_counter()-started)*1000)})
_KNOWN_ERROR_CODES=frozenset({'binary_not_text','docx_entry_limit','docx_unsafe_member','docx_expansion_limit','docx_required_parts','docx_active_content','xml_dtd_forbidden','xml_malformed','archive_corrupted','docx_body_missing','xlsx_required_parts','pptx_required_parts','unsafe_pdfium_features','pdf_parser_unavailable','pdf_page_limit','pdf_corrupted','image_format_unsupported','image_pixel_limit','image_corrupted','one_audio_stream_required','ogg_codec_not_opus','audio_duration_limit','audio_sample_invalid','audio_truncated','empty_audio','request_shape','format_or_size_limit','source_byte_limit','parsed_text_limit'})
def _classify_parse_error(error):
 if isinstance(error,ValueError) and str(error) in _KNOWN_ERROR_CODES:return str(error)
 if isinstance(error,zipfile.BadZipFile):return 'archive_corrupted'
 cls_name=type(error).__name__
 if cls_name=='XMLSyntaxError':return 'xml_malformed'
 if cls_name=='PdfiumError':return 'pdf_corrupted'
 if cls_name=='DecompressionBombError':return 'image_pixel_limit'
 if cls_name=='UnidentifiedImageError':return 'image_corrupted'
 return 'parse_failed'
if __name__=='__main__':
 try:main()
 except Exception:emit({'type':'fatal','code':'worker_start_or_protocol_failed'});raise SystemExit(1)
