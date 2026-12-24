"""Controlled local BGE ONNX export with numerical conformance against the pinned original."""
import hashlib
import json
from pathlib import Path
import os
os.environ['HF_HUB_OFFLINE']='1';os.environ['TRANSFORMERS_OFFLINE']='1'
import numpy as np
import torch
from transformers import AutoTokenizer,AutoModel
import onnxruntime as ort

ROOT=Path(__file__).resolve().parents[2]
base=ROOT/'data/models/embedding'
torch.set_num_threads(4)
tokenizer=AutoTokenizer.from_pretrained(base,local_files_only=True,trust_remote_code=False)
model=AutoModel.from_pretrained(base,local_files_only=True,trust_remote_code=False,attn_implementation='eager').eval()
class Encoder(torch.nn.Module):
    def __init__(self,model):super().__init__();self.model=model
    def forward(self,input_ids,attention_mask,token_type_ids):
        result=self.model(input_ids=input_ids,attention_mask=attention_mask,token_type_ids=token_type_ids).last_hidden_state[:,0]
        return torch.nn.functional.normalize(result,p=2,dim=1)
encoder=Encoder(model).eval()
input_names=['input_ids','attention_mask','token_type_ids']
sample=tokenizer(['本月工作记录','为这个句子生成表示以用于检索相关文章：灯塔项目完成了哪些工作？'],padding=True,return_tensors='pt')
path=base/'encoder.onnx'
torch.onnx.export(encoder,tuple(sample[k] for k in input_names),str(path),input_names=input_names,output_names=['embeddings'],opset_version=17,dynamic_axes={**{k:{0:'batch',1:'tokens'} for k in input_names},'embeddings':{0:'batch'}},dynamo=False,external_data=False)
options=ort.SessionOptions();options.intra_op_num_threads=4;options.inter_op_num_threads=1
session=ort.InferenceSession(str(path),sess_options=options,providers=['CPUExecutionProvider'])
cases=[['预算核对已完成。'],['长记录'+('工作项目证据与修订。'*25),'短句'],['问题清单','计划提交','已提交并收到回执']]
max_error=0.0;min_cosine=1.0
for texts in cases:
    batch=tokenizer(texts,padding=True,truncation=False,return_tensors='pt')
    with torch.inference_mode():expected=encoder(*(batch[k] for k in input_names)).numpy()
    actual=session.run(None,{k:batch[k].numpy() for k in input_names})[0]
    max_error=max(max_error,float(np.max(np.abs(expected-actual))))
    min_cosine=min(min_cosine,float(np.min(np.sum(expected*actual,axis=1))))
    assert np.allclose(expected,actual,atol=1e-5,rtol=1e-4)
report={'opset':17,'cases':len(cases),'max_absolute_error':max_error,'min_cosine':min_cosine,'sha256':hashlib.sha256(path.read_bytes()).hexdigest(),'export_script_sha256':hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),'torch':torch.__version__,'onnxruntime':ort.__version__}
(base/'conversion.json').write_text(json.dumps(report,indent=2)+'\n',encoding='utf8')
print(json.dumps(report))
