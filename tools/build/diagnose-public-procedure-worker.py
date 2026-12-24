"""Inspect an explicitly public procedure probe without changing the model worker.

Not a production invocation or quality pass. Public native output stays ignored.
The diagnostic uses the same AppContainer/command and adds local failure detail.
"""
from pathlib import Path
import argparse,io,json,sys
ROOT=Path(__file__).resolve().parents[2]
request=json.loads((ROOT/'artifacts/procedures/public-diagnostic-request.json').read_text(encoding='utf8'))
text=json.loads(request['input']['text'])
assert text['scope']['purpose']=='公开工程资料的本地草稿准备，仅字节/版本核对'
assert all(s['text'].startswith('本机测试程序实际') for s in text['sources'])
output=ROOT/'.local/procedure-worker-public-diagnostic';output.mkdir(exist_ok=True)
broker=ROOT/'workers/inference/host/broker.py';source=broker.read_text(encoding='utf8')
source=source.replace("data=None;text=out.decode('utf8')","data=None;text=out.decode('utf8');Path(DIAGNOSTIC_OUTPUT).write_text(text,encoding='utf8')")
source=source.replace("except Exception as error:emit({'type':'error','request_id':request_id,'code':type(error).__name__})","except Exception as error:emit({'type':'error','request_id':request_id,'code':type(error).__name__,'public_fixture_diagnostic':str(error)})")
namespace={'__name__':'public_fixture_diagnostic','__file__':str(broker),'DIAGNOSTIC_OUTPUT':str(output/'native-output.txt')}
if '--verbatim-broker-path' in sys.argv:namespace['__file__']='\\\\?\\'+str(broker)
exec(compile(source,str(broker),'exec'),namespace)
sys.stdin=io.TextIOWrapper(io.BytesIO((json.dumps(request,ensure_ascii=False)+'\n').encode('utf8')),encoding='utf8')
args=argparse.Namespace(site_packages=str(ROOT/'.venv/Lib/site-packages'),schema=str(ROOT/'specs/models/inference.schema.json'),model_root=str(ROOT/'data/models/understanding'),model_identity=request['model_identity'],memory_mb=6144)
if '--verbatim-model-path' in sys.argv:args.model_root='\\\\?\\'+args.model_root
namespace['native'](args)
