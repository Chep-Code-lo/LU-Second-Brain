"""Serial isolated trials. Inputs to the model omit expected labels."""
import hashlib, json, sys, time
from pathlib import Path
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
from transport import Worker
from decoding import KINDS
P=Path.cwd().resolve()
assert P.name=='phase-8a-closure-profile'
def load(p):return json.loads(p.read_text(encoding='utf8'))
def save(name,value):
    p=P/'results'/(name+'.json');tmp=p.with_suffix('.writing')
    tmp.write_text(json.dumps(value,ensure_ascii=False),encoding='utf8');tmp.replace(p)
def gen(split):
    rows=[]
    with Worker(P,'qwen') as worker:
        for case in load(HERE/(split+'-generation.json')):
            sources=case['sources']
            for i,s in enumerate(sources):
                context=[o for j,o in enumerate(sources) if j!=i]+[s] if case['task']=='summary' else [s]
                packet={'task':'select-span' if case['task']=='summary' else 'classify-span','sources':context}
                response=worker.request(packet)
                raw=response['value']
                rows.append(dict(case=case['id'],index=i,raw=raw,metrics=response['metrics'],revision=s['revision'],
                         digest=hashlib.sha256(s['text'].encode()).hexdigest()))
                save(split+'-generation',dict(model=worker.identity,rows=rows))
def enc(split):
    fixture=HERE/(split+'-retrieval.json');d=load(fixture)
    sources=[s for s in d['records'] if s['state']=='active']
    out={}
    with Worker(P,'e5') as w:
        for k,rows in [('passages',[s['body'] for s in sources]),('queries',[q['text'] for q in d['queries']])]:
            v=[]
            for i in range(0,len(rows),16):
                v+=w.request(dict(mode='passage' if k=='passages' else 'query',texts=rows[i:i+16]))['value']
            out[k]=v
        out.update(ids=[s['id'] for s in sources],corpus_sha256=hashlib.sha256(fixture.read_bytes()).hexdigest(),identity=w.identity['revision'])
    (P/'evaluation'/(split+'-vectors.json')).write_text(json.dumps(out),encoding='utf8')
if __name__=='__main__':
    {'generate':gen,'encode':enc}[sys.argv[1]](sys.argv[2])
