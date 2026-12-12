"""Check published LFS hashes, Git blobs, actual SHA-256 and safetensors format without loading weights."""
from pathlib import Path
import json,hashlib,struct,importlib.metadata,shutil
ROOT=Path.cwd().resolve()
assert ROOT.name=='phase-8a-final-profile'
HERE=Path(__file__).resolve().parent
spec=json.loads((HERE/'alternative.json').read_text())
folder=ROOT/'models/qwen3'
rows=[]
for item in spec['files']:
    file=(folder/item['name']).resolve(strict=True)
    assert file.parent==folder and file.stat().st_size==item['size']
    with file.open('rb') as fp:sha=hashlib.file_digest(fp,'sha256').hexdigest()
    if item['sha256']:assert sha==item['sha256']
    else:
        data=file.read_bytes();assert hashlib.sha1(b'blob '+str(len(data)).encode()+b'\0'+data).hexdigest()==item['git_blob']
    rows.append(dict(name=file.name,sha256=sha,bytes=file.stat().st_size))
assert {p.name for p in folder.iterdir()}=={i['name'] for i in rows}
index=json.loads((folder/'model.safetensors.index.json').read_text())['weight_map']
seen={}
for shard in set(index.values()):
    with (folder/shard).open('rb') as fp:
        n=struct.unpack('<Q',fp.read(8))[0];assert n<2000000
        header=json.loads(fp.read(n))
        for k,x in header.items():
            if k=='__metadata__':continue
            assert k not in seen and x['dtype']=='BF16' and 0<=x['data_offsets'][0]<x['data_offsets'][1]<= (folder/shard).stat().st_size-8-n
            seen[k]=shard
assert seen==index and json.loads((folder/'config.json').read_text())['model_type']=='qwen3'
assert json.loads((folder/'tokenizer_config.json').read_text())['chat_template']
report=dict(files=rows,tensors=len(index),dtype='BF16',packages={x:importlib.metadata.version(x) for x in ('transformers','torch','onnxruntime','psutil','safetensors')},free_disk_bytes=shutil.disk_usage(ROOT).free)
(ROOT/'results/artifact-verified.json').write_text(json.dumps(report,indent=2))
