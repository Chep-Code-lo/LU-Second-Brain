"""Anonymous transport for the single approved pinned artifact. Separate from inference."""
from pathlib import Path
import hashlib, json, os, shutil, sys, time, urllib.request, urllib.parse
root=Path.cwd().resolve()
assert root.name=='phase-8a-final-profile'
spec=json.loads((Path(__file__).parent/'alternative.json').read_text())
rev='cdbee75f17c01a7cc42f958dc650907174af0554'
assert spec['revision']==rev and sum(i['size'] for i in spec['files'])==8060907830
class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,req,fp,code,msg,headers,newurl):
        dest=urllib.parse.urlsplit(newurl)
        if dest.scheme!='https' or not(dest.hostname=='huggingface.co' or dest.hostname.endswith(('.huggingface.co','.hf.co','.xethub.hf.co'))):
            raise ValueError('redirect outside approved artifact distribution')
        return super().redirect_request(req,fp,code,msg,headers,newurl)
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}),Redirect())
folder=root/'models/qwen3'
folder.mkdir(exist_ok=True)
def verify(path,item):
    if path.stat().st_size!=item['size']:return False
    with path.open('rb') as f:
        if item['sha256']:return hashlib.file_digest(f,'sha256').hexdigest()==item['sha256']
        data=f.read();return hashlib.sha1(b'blob '+str(len(data)).encode()+b'\0'+data).hexdigest()==item['git_blob']
for item in spec['files']:
    name=item['name'];assert Path(name).name==name
    final=folder/name;part=folder/(name+'.part')
    if final.exists():
        assert verify(final,item)
        continue
    for attempt in range(5):
        start=part.stat().st_size if part.exists() else 0
        if start==item['size']:break
        assert start<item['size']
        url='https://huggingface.co/Qwen/Qwen3-4B-Instruct-2507/resolve/'+rev+'/'+name
        try:
            req=urllib.request.Request(url,headers={'Range':f'bytes={start}-'} if start else {})
            with opener.open(req,timeout=60) as incoming:
                if start and (incoming.status!=206 or not incoming.headers.get('Content-Range','').startswith(f'bytes {start}-')):raise ValueError('unexpected range')
                with part.open('ab' if start else 'wb') as out:shutil.copyfileobj(incoming,out,1024*1024)
        except OSError as error:
            print(name,attempt,type(error).__name__,flush=True);time.sleep(1+attempt)
    assert verify(part,item),name
    os.replace(part,final);print(name,item['size'],flush=True)
