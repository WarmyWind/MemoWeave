import json
import sys
request=json.loads(sys.stdin.buffer.readline())
try:
    with open(request['path'],'rb') as source:data=source.read()
    print(json.dumps({'read':len(data)}),flush=True)
except OSError as error:print(json.dumps({'error':error.winerror,'errno':error.errno}),flush=True)
