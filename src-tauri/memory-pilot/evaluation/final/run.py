"""Run a frozen synthetic split with one pinned, owned, offline worker."""
import hashlib,json,sys,time
from pathlib import Path
import psutil
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
from transport import Worker
from final.resources import admit
P=Path.cwd().resolve()
assert P.name=='phase-8a-final-profile' and HERE.is_relative_to(P/'source')
def read(p):return json.loads(p.read_text(encoding='utf8'))
def save(p,d):
    nxt=p.with_suffix('.writing');nxt.write_text(json.dumps(d,ensure_ascii=False),encoding='utf8');nxt.replace(p)
def seal():
    for path,digest in read(P/'results/frozen.json')['sources'].items():
        assert hashlib.sha256((P/'source'/path).read_bytes()).hexdigest()==digest,path
def run(mode,split):
    if split=='held' or mode=='generate':seal()
    engine='e5' if mode=='encode' else split
    result=P/'results'/f'{mode}-{split}.json'
    assert not result.exists()
    ram=psutil.virtual_memory().available
    try:admit(engine)
    except MemoryError as err:
        save(P/'results'/f'deferred-{engine}.json',dict(reason=str(err),available=ram,at=time.time()));raise
    with Worker(P,engine,deadline=180) as w:
        if mode=='encode':
            fixture=HERE/(split+'.json');d=read(fixture);active=[r for r in d['records'] if r['state']=='active']
            v=dict(ids=[r['id'] for r in active],identity=w.identity['revision'],corpus_sha256=hashlib.sha256(fixture.read_bytes()).hexdigest())
            times=[]
            for key,rows in [('passages',[r['body'] for r in active]),('queries',[q['text'] for q in d['queries']])]:
                v[key]=[]
                step=16 if key=='passages' else 1
                for i in range(0,len(rows),step):
                    begin=time.perf_counter()
                    x=w.request(dict(mode='passage' if key=='passages' else 'query',texts=rows[i:i+step]))
                    times.append(dict(stage=key,wall_ms=(time.perf_counter()-begin)*1000,metrics=x['metrics']))
                    v[key].extend(x['value'])
            save(P/'evaluation'/(split+'-vectors.json'),v);save(result,dict(identity=w.identity,times=times))
        else:
            rows=[]
            for case in read(HERE.parent/'closure/held-generation.json'):
                for i,s in enumerate(case['sources']):
                    rest=[x for j,x in enumerate(case['sources']) if j!=i] if case['task']=='summary' else []
                    x=w.request(dict(task='select-span' if case['task']=='summary' else 'classify-span',sources=rest+[s]))
                    rows.append(dict(case=case['id'],index=i,raw=x['value'],metrics=x['metrics'],revision=s['revision'],digest=hashlib.sha256(s['text'].encode()).hexdigest()))
                    save(result.with_suffix('.partial'),dict(model=w.identity,rows=rows))
            save(result,dict(model=w.identity,rows=rows))
if __name__=='__main__':run(*sys.argv[1:])
