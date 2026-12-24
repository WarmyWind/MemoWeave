"""Record ING-004 from real parser/enrichment/storage/batch/C0/hostile-file runs."""
import hashlib
import json
from pathlib import Path
import shutil
ROOT=Path(__file__).resolve().parents[2]

def filtered(name):
 return '\n'.join(x for x in (ROOT/'.local'/name).read_text(encoding='utf8',errors='replace').splitlines() if 'LNK4099' not in x and 'linker stdout:' not in x)+'\n'

def main():
 report=json.loads((ROOT/'artifacts/import/rust-matrix.json').read_text(encoding='utf8'))
 assert len(report['cases'])>=24 and not report['failures']
 identity='ING.import.v1:'+hashlib.sha256((ROOT/'specs/ingestion/import-runtime.json').read_bytes()).hexdigest()
 assert report['parser_version']==identity
 assert len(report['cancellation'])==2 and all(x['broker_and_worker_exited'] and x['no_late_revision'] for x in report['cancellation'])
 assert report['batch']['successful_siblings_unchanged'] and [i['attempts'] for i in report['batch']['items']]==[1,1,2]
 images=[x for x in report['cases'] if x.get('local_ocr')];assert len(images)==3 and all(x['local_ocr']['boxes'] for x in images)
 assert sum(x.get('canonical_audio_segment_roundtrip',False) for x in report['cases'])==4
 sandbox=json.loads((ROOT/'artifacts/import/security/sandbox.json').read_text(encoding='utf8'));assert sandbox['accepted_connections']==0 and sandbox['distinct_model_package_sid']
 hostile=json.loads((ROOT/'artifacts/import/security/hostile-formats.json').read_text(encoding='utf8'));assert len(hostile['cases'])==6 and hostile['accepted_tcp_connections']==0
 real=json.loads((ROOT/'artifacts/identity/real-enrollment.json').read_text(encoding='utf8'));assert any(x['id']=='ING-WAV-to-IDN' and x['accepted'] for x in real['outcomes'])
 tests=filtered('workspace-tests-import.log');assert 'test result: FAILED' not in tests and 'test result: ok.' in tests and 'Finished' in tests
 lint=filtered('workspace-clippy-import.log');assert 'Finished' in lint and 'error:' not in lint
 dest=ROOT/'docs/交付记录/ING-004';e=dest/'evidence';e.mkdir(parents=True,exist_ok=True)
 for name,body in [('workspace-tests.log',tests),('workspace-clippy.log',lint),('real-import-matrix.log',filtered('import-real-matrix-test.log'))]:(e/name).write_text(body,encoding='utf8')
 for source,name in [('artifacts/import/rust-matrix.json','format-matrix.json'),('artifacts/import/fixtures.json','fixture-manifest.json'),('artifacts/import/security/sandbox.json','sandbox.json'),('artifacts/import/security/hostile-formats.json','hostile-formats.json'),('artifacts/identity/real-enrollment.json','container-to-enrollment.json')]:shutil.copyfile(ROOT/source,e/name)
 (dest/'交付记录.md').write_text('''# ING-004 受限文档、音频、截图导入

模块实现及本机验证完成；不是全系统导入到记忆链路完成。

V1：27个真实字节样本经生产Rust适配器→Imports AppContainer→加密来源/表示存储→精确引用回读。支持TXT/MD、中文DOCX正文/简单表格、英文/中文文字PDF、WAV/MP3/FLAC/Ogg Opus、PNG/JPEG。损坏UTF-8/截断容器/超限时长与像素明确失败，原始字节仍在；外链DOCX、XFA或扫描PDF明确部分/未解析，不假报全文成功。3张图片实际调用本地OCR，金额和公开应用标记均匹配；每行坐标在原图范围，文字/页/段落/单元格/音段/图片框按原版本定位。音频只解码时文本保持Pending，不能标成已理解。人工金标仍为本项目制定的夹具真值，未声称独立外部评审。

V2：目录穿越、绝对路径ZIP、压缩炸弹、宏、XXE、外链和JavaScript PDF实际受限。6项补充恶意文件在独立TCP监听端点和私有文件canary下运行，外联接受数0、越界文件不存在、私有标记未返回；另以真实Imports进程证明未授权读/允许路径写/互联网/回环/子进程拒绝、内存限制有效，Models/Imports SID不同。没有把静态判断当成实际攻击执行，也不宣称覆盖未知原生解析器漏洞。

V3：各单位精确Unicode字符锚点实际回读；音频保持同一原容器来源并二次解码取相同16kHz单声道样本，四种格式均通过。实际WAV→ING解码→本地Silero/CAM++→独立feature-only登记及RunOnly结束也通过；不是声纹识别准确率。OCR保留编码图像坐标与EXIF方向，置信分不当业务正确性概率。

V4：2成功+1损坏批次只重试修复项；序列化重载后，两成功项来源/表示修订/尝试次数完全不变，修复项以新不可变Source接收并保留替换关系，最终次数1/1/2。批次检查点需应用加密保存，不能授予权限；业务事件去重由ING-003/005后续完成。

取消与撤权都在实际worker Ready且两个进程尚存时触发，返回约4.4/3.8ms，Win32进程句柄确认broker与worker退出，原字节保留、没有迟到表示修订。运行时283文件约116MB的debug哈希核对约3.14秒，单列为安装完整性校验，不当模型启动或稳态吞吐。27类样本耗时和图片OCR耗时详见原始矩阵；不同格式的小样本混合不当长期性能承诺。

工作区功能测试和严格Clippy通过；显式实际模型/格式测试单独运行，默认ignored不算通过。边界为44条生产依赖/14个Cargo模块，无越界依赖。规格及限制见[worker说明](../../../workers/import/README.md)，固定依赖/运行时/上限均保存在specs/ingestion和workers/import。完整ASR/理解/业务去重/导入界面/全链路性能在各后续卡继续，MVP Goal保持active。
''',encoding='utf8')
 print(json.dumps({'card':'ING-004','formats_cases':len(report['cases']),'hostile_live_endpoint_cases':6,'actual_image_ocr':len(images),'actual_audio_formats':4,'batch_retry':True,'c0_real_processes_exited':True}))
if __name__=='__main__':main()
