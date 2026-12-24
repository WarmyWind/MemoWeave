"""Explicit local operator readiness probe. Runs no application jobs and receives no private store handles."""
from __future__ import annotations
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import time
os.environ['HF_HUB_OFFLINE']='1';os.environ['TRANSFORMERS_OFFLINE']='1';os.environ['HF_HUB_DISABLE_TELEMETRY']='1'

def probe(capability,root):
    import numpy as np
    import onnxruntime as ort
    options=ort.SessionOptions();options.intra_op_num_threads=4;options.inter_op_num_threads=1
    if capability=='embedding':
        from tokenizers import Tokenizer
        tokenizer=Tokenizer.from_file(str(root/'tokenizer.json'))
        tokenizer.enable_padding(pad_id=0,pad_token='[PAD]')
        inputs=tokenizer.encode_batch(['本月完成哪些工作？','预算核对已经完成。'])
        session=ort.InferenceSession(str(root/'encoder.onnx'),sess_options=options,providers=['CPUExecutionProvider'])
        result=session.run(None,{'input_ids':np.array([x.ids for x in inputs],dtype=np.int64),'attention_mask':np.array([x.attention_mask for x in inputs],dtype=np.int64),'token_type_ids':np.array([x.type_ids for x in inputs],dtype=np.int64)})[0]
        assert result.shape==(2,512) and np.isfinite(result).all()
        assert np.allclose(np.linalg.norm(result,axis=1),1,atol=1e-5)
        return {'dimension':512,'batch_size':2,'norms':np.linalg.norm(result,axis=1).tolist()}
    if capability=='vad':
        session=ort.InferenceSession(str(root/'silero_vad.onnx'),sess_options=options,providers=['CPUExecutionProvider'])
        result=session.run(None,{'x':np.zeros((1,512),np.float32),'h':np.zeros((2,1,64),np.float32),'c':np.zeros((2,1,64),np.float32)})
        assert len(result)==3 and np.isfinite(result[0]).all()
        return {'silence_probability':float(result[0][0,0])}
    if capability in ('asr','speaker'):
        import sherpa_onnx
        import soundfile as sf
        audio,sr=sf.read(root.parent/'asr/test_wavs/zh.wav',dtype='float32')
        if capability=='asr':
            model=sherpa_onnx.OfflineRecognizer.from_sense_voice(model=str(root/'model.int8.onnx'),tokens=str(root/'tokens.txt'),num_threads=4,provider='cpu',use_itn=False)
            stream=model.create_stream();stream.accept_waveform(sr,audio);model.decode_stream(stream)
            assert stream.result.text
            return {'audio_seconds':len(audio)/sr,'text':stream.result.text}
        config=sherpa_onnx.SpeakerEmbeddingExtractorConfig(model=str(root/'3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx'),num_threads=4,provider='cpu')
        extractor=sherpa_onnx.SpeakerEmbeddingExtractor(config)
        stream=extractor.create_stream();stream.accept_waveform(sr,audio);stream.input_finished()
        assert extractor.is_ready(stream)
        vector=np.array(extractor.compute(stream));assert vector.shape==(192,) and np.isfinite(vector).all()
        return {'dimension':192,'audio_seconds':len(audio)/sr,'norm_before_normalization':float(np.linalg.norm(vector))}
    if capability=='ocr':
        from rapidocr_onnxruntime import RapidOCR
        from PIL import Image,ImageDraw,ImageFont
        model=RapidOCR(det_model_path=str(root/'ch_PP-OCRv4_det_infer.onnx'),rec_model_path=str(root/'ch_PP-OCRv4_rec_infer.onnx'),cls_model_path=str(root/'ch_ppocr_mobile_v2.0_cls_infer.onnx'),intra_op_num_threads=4,inter_op_num_threads=1)
        img=Image.new('RGB',(720,120),'white');draw=ImageDraw.Draw(img)
        font=ImageFont.truetype('C:/Windows/Fonts/arial.ttf',32)
        draw.text((20,30),'MemoWeave 2026 project review',fill='black',font=font)
        result,_=model(np.asarray(img));assert result
        return {'lines':len(result),'operator_fixture':'authored text image, not a quality benchmark'}
    raise ValueError('unsupported probe capability')

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8')
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('capability',choices=['asr','speaker','vad','embedding','ocr']);parser.add_argument('root');args=parser.parse_args()
    start=time.perf_counter()
    try:
        result=probe(args.capability,Path(args.root).resolve())
        print(json.dumps({'ready':True,'capability':args.capability,'seconds':time.perf_counter()-start,'result':result},ensure_ascii=False))
    except Exception as error:
        print(json.dumps({'ready':False,'capability':args.capability,'error_type':type(error).__name__,'seconds':time.perf_counter()-start}))
        raise SystemExit(1)
