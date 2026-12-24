"""Inspect primary publisher sample links without downloading the full corpus."""
from html.parser import HTMLParser
import json
import urllib.request
import re
import truststore
truststore.inject_into_ssl()
class Links(HTMLParser):
    urls=[]
    def handle_starttag(self,tag,attrs):
        data=dict(attrs)
        if tag in ('script','source','audio','iframe'):print(json.dumps({'tag':tag,'src':data.get('src')}))
        if tag=='script' and data.get('src'):self.urls.append(data['src'])
request=urllib.request.Request('https://www.aishelltech.com/aishell_4',headers={'User-Agent':'Mozilla/5.0'})
with urllib.request.urlopen(request,timeout=45) as response:html=response.read().decode('utf8')
print('html_bytes',len(html));links=Links();links.feed(html)
for url in links.urls:
    with urllib.request.urlopen(url,timeout=45) as response:script=response.read().decode('utf8')
    print('script_bytes',len(script))
    for link in sorted(set(re.findall(r'https?[^\s"\x27<>\\]+',script))):
        if any(x in link.lower() for x in ('wav','mp3','zip','tar','oss','aishell','pdf')):print(link[:500])
