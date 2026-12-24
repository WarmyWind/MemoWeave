"""Byte-only local model service. This program runs inside a no-network AppContainer.

Arguments are installation paths supplied by the broker. Request payloads cannot
select files, URLs, operators, interpreters, shell commands or model weights.
"""
from __future__ import annotations
import argparse
import base64
import io
import json
from pathlib import Path
import sys
import time

MAX_INPUT=8*1024*1024
MAX_OUTPUT=2*1024*1024

def output(value):
    raw=json.dumps(value,ensure_ascii=False,allow_nan=False,separators=(',',':')).encode('utf8')
    if len(raw)>MAX_OUTPUT:raise ValueError('output_limit')
    sys.stdout.buffer.write(raw+b'\n');sys.stdout.buffer.flush()

def audio_input(value):
    import numpy as np
    if value['kind']!='audio' or value['sample_rate']!=16000 or value['channels']!=1:raise ValueError('audio_contract')
    raw=base64.b64decode(value['pcm_f32_base64'],validate=True)
    if len(raw)%4 or not 640<=len(raw)<=16000*60*4:raise ValueError('audio_limit')
    samples=np.frombuffer(raw,dtype='<f4')
    if not np.isfinite(samples).all() or np.max(np.abs(samples))>2:raise ValueError('audio_samples')
    return samples

class Operator:
    def __init__(self,capability,root):
        import onnxruntime as ort
        self.capability=capability;self.root=root
        options=ort.SessionOptions();options.intra_op_num_threads=4;options.inter_op_num_threads=1
        options.log_severity_level=3
        if capability in ('vad','embedding'):
            self.session=ort.InferenceSession(str(root/('silero_vad.onnx' if capability=='vad' else 'encoder.onnx')),sess_options=options,providers=['CPUExecutionProvider'])
        if capability=='embedding':
            from tokenizers import Tokenizer
            self.tokenizer=Tokenizer.from_file(str(root/'tokenizer.json'))
            self.tokenizer.enable_truncation(max_length=512)
            self.tokenizer.enable_padding(pad_id=0,pad_token='[PAD]')
        if capability=='asr':
            import sherpa_onnx
            self.model=sherpa_onnx.OfflineRecognizer.from_sense_voice(model=str(root/'model.int8.onnx'),tokens=str(root/'tokens.txt'),num_threads=4,provider='cpu',use_itn=True)
        if capability=='speaker':
            import sherpa_onnx
            config=sherpa_onnx.SpeakerEmbeddingExtractorConfig(model=str(root/'3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx'),num_threads=4,provider='cpu')
            self.model=sherpa_onnx.SpeakerEmbeddingExtractor(config)
        if capability=='ocr':
            from rapidocr_onnxruntime import RapidOCR
            self.model=RapidOCR(det_model_path=str(root/'ch_PP-OCRv4_det_infer.onnx'),rec_model_path=str(root/'ch_PP-OCRv4_rec_infer.onnx'),cls_model_path=str(root/'ch_ppocr_mobile_v2.0_cls_infer.onnx'),intra_op_num_threads=4,inter_op_num_threads=1)
    def infer(self,value):
        import numpy as np
        cap=self.capability
        warnings=[]
        if cap=='embedding':
            if value['kind']!='text_batch' or not 1<=len(value['texts'])<=64 or any(not isinstance(s,str) or len(s.encode('utf8'))>16384 for s in value['texts']):raise ValueError('text_batch_limit')
            texts=[('为这个句子生成表示以用于检索相关文章：'+s if value['is_query'] else s) for s in value['texts']]
            inputs=self.tokenizer.encode_batch(texts)
            feeds={'input_ids':np.array([x.ids for x in inputs],dtype=np.int64),'attention_mask':np.array([x.attention_mask for x in inputs],dtype=np.int64),'token_type_ids':np.array([x.type_ids for x in inputs],dtype=np.int64)}
            vectors=self.session.run(None,feeds)[0]
            if vectors.shape!=(len(texts),512) or not np.isfinite(vectors).all():raise ValueError('embedding_shape')
            # Exported graph implements CLS + L2; no silent embedding-space change.
            if not np.allclose(np.linalg.norm(vectors,axis=1),1,atol=1e-4):raise ValueError('embedding_norm')
            if any(x.overflowing for x in inputs):warnings.append('input_truncated_512_tokens')
            return {'kind':'embedding','vectors':vectors.tolist(),'dimension':512,'token_counts':[sum(x.attention_mask) for x in inputs]},warnings
        if cap=='ocr':
            from PIL import Image
            if value['kind']!='image' or value['mime_type'] not in ('image/png','image/jpeg'):raise ValueError('image_contract')
            raw=base64.b64decode(value['encoded_base64'],validate=True)
            if len(raw)>6*1024*1024:raise ValueError('image_byte_limit')
            Image.MAX_IMAGE_PIXELS=16_000_000
            with Image.open(io.BytesIO(raw)) as image:
                if image.width*image.height>16_000_000:raise ValueError('image_pixel_limit')
                width,height=image.size;array=np.asarray(image.convert('RGB'))
            lines,_=self.model(array)
            return {'kind':'ocr','lines':[{'text':line[1],'quadrilateral':np.asarray(line[0]).tolist(),'score':float(line[2])} for line in (lines or [])],'image_width':width,'image_height':height},warnings
        samples=audio_input(value)
        if cap=='asr':
            stream=self.model.create_stream();stream.accept_waveform(16000,samples);self.model.decode_stream(stream)
            offset=value['offset_ms'];duration=round(len(samples)*1000/16000)
            # SenseVoice does not provide calibrated word timestamps/confidence.
            return {'kind':'asr','segments':[{'start_ms':offset,'end_ms':offset+duration,'text':stream.result.text,'language':None,'confidence':None}]},['segment_times_are_input_chunk_bounds']
        if cap=='speaker':
            if len(samples)<16000:raise ValueError('speaker_audio_too_short')
            stream=self.model.create_stream();stream.accept_waveform(16000,samples);stream.input_finished()
            if not self.model.is_ready(stream):raise ValueError('speaker_not_ready')
            vector=np.asarray(self.model.compute(stream),dtype=np.float32);norm=np.linalg.norm(vector)
            if vector.shape!=(192,) or not np.isfinite(vector).all() or norm<=0:raise ValueError('speaker_shape')
            return {'kind':'speaker','vector':(vector/norm).tolist(),'dimension':192,'audio_ms':round(len(samples)*1000/16000)},warnings
        if cap=='vad':
            h=np.zeros((2,1,64),np.float32);c=h.copy();spans=[];start=None;last_speech=0
            for position in range(0,len(samples),512):
                frame=np.zeros((1,512),np.float32);chunk=samples[position:position+512];frame[0,:len(chunk)]=chunk
                probability,h,c=self.session.run(None,{'x':frame,'h':h,'c':c})
                if float(probability[0,0])>=.5:
                    if start is None:start=max(0,position-1600)
                    last_speech=min(len(samples),position+512)
                elif start is not None and position-last_speech>=4800:
                    if last_speech-start>=4000:spans.append({'start_sample':start,'end_sample':min(len(samples),last_speech+1600)})
                    start=None
            if start is not None and last_speech-start>=4000:spans.append({'start_sample':start,'end_sample':min(len(samples),last_speech+1600)})
            return {'kind':'vad','segments':spans,'covered_samples':len(samples)},warnings
        raise ValueError('unsupported_capability')

def serve(args):
    sys.path.insert(0,str(Path(args.site_packages).resolve()))
    from jsonschema import Draft7Validator
    schema=json.loads(Path(args.schema).read_text(encoding='utf8'))
    def validator(name):return Draft7Validator({'$ref':'#/definitions/'+name,'definitions':schema['definitions']})
    request_validator=validator('InferenceRequest');result_validator=validator('InferenceResult')
    output({'type':'progress','phase':'loading'})
    model=Operator(args.capability,Path(args.model_root))
    output({'type':'ready','capability':args.capability,'model_identity':args.model_identity,'isolation':'windows_appcontainer'})
    for raw in iter(lambda:sys.stdin.buffer.readline(MAX_INPUT+1),b''):
        if len(raw)>MAX_INPUT:raise ValueError('input_limit')
        request_id=None
        try:
            request=json.loads(raw);request_id=request.get('request_id');request_validator.validate(request)
            if request['capability']!=args.capability or request['model_identity']!=args.model_identity:raise ValueError('wrong_model')
            start=time.perf_counter();value,warnings=model.infer(request['input'])
            result={key:request[key] for key in ('request_id','model_identity','input_revision','epochs','use_scope')}
            result.update(output=value,processing_ms=round((time.perf_counter()-start)*1000),warnings=warnings)
            # Embedding and speaker vectors are already finite- and shape-verified via NumPy;
            # skip per-float Draft7Validator iteration over up to 64x512 floats.
            if value['kind']=='embedding':
                result_validator.validate({**result,'output':{**value,'vectors':[[0.0]]}})
            elif value['kind']=='speaker':
                result_validator.validate({**result,'output':{**value,'vector':[0.0]}})
            else:
                result_validator.validate(result)
            output({'type':'result','schema_valid':True,'semantic_adoption':'unreviewed','result':result})
        except Exception as error:
            # Error messages from a parser can contain raw source; expose only class.
            output({'type':'error','request_id':request_id,'code':type(error).__name__})

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ('site-packages','schema','capability','model-root','model-identity'):parser.add_argument('--'+name,required=True)
    try:serve(parser.parse_args())
    except Exception as error:
        output({'type':'fatal','code':type(error).__name__});raise SystemExit(1)
