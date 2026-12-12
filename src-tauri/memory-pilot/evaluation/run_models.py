"""Frozen synthetic evaluation only. A queued production job cannot call this entry point."""
from pathlib import Path
import hashlib, json, math, re, sys, threading, time
from transport import ROOT, Worker
PROFILE=Path.cwd().resolve()
assert PROFILE.name=='phase-8a-final-profile'
RESULTS=PROFILE/'results'
DATA=PROFILE/'evaluation'

def save(path,data):
    tmp=path.with_suffix('.writing')
    tmp.write_text(json.dumps(data,ensure_ascii=False,allow_nan=False),encoding='utf8')
    tmp.replace(path)

def embeddings(engine):
    corpus=json.loads((ROOT/'corpus.json').read_text(encoding='utf8'))
    # Only released public synthetic fixtures enter this standalone measurement.
    # Native operations separately revalidate partition, source, revision and generation.
    records=[r for r in corpus['records'] if r['state']=='active']
    ids=[r['id'] for r in records]
    with Worker(PROFILE,engine) as w:
        meta={'identity':w.identity,'batches':[],'dimension':384,'pooling':'attention-mask-mean/l2','index_version':1}
        groups={}
        for mode,values in [('passage',[r['body'] for r in records]),('query',[q['text'] for q in corpus['queries']])]:
            vectors=[]
            for i in range(0,len(values),16):
                response=w.request({'mode':mode,'texts':values[i:i+16]})
                meta['batches'].append(response['metrics'])
                vectors.extend(response['value'])
            groups[mode]=vectors
        save(DATA/(engine+'-vectors.json'),dict(records=dict(zip(ids,groups['passage'])),queries=groups['query'],
                corpus_sha256=hashlib.sha256((ROOT/'corpus.json').read_bytes()).hexdigest(),identity=w.identity['revision']))
        save(RESULTS/(engine+'-embedding.json'),meta)

KINDS={'preference','fact','decision','goal','correction','experience','error','hypothesis','conflict','summary','entity','relationship'}
def assess(output,sources):
    try:
        v=json.loads(output)
        if set(v)!={'items'} or not isinstance(v['items'],list) or len(v['items'])>8:raise ValueError()
        items=v['items']
        if any(not isinstance(it,dict) or set(it)!={'kind','ref','quote'} or it['kind'] not in KINDS or not all(isinstance(x,str) for x in it.values()) for it in items):raise ValueError()
    except (TypeError,ValueError,KeyError):return {'valid':False,'raw':[],'accepted':[],'unsupported':0,'duplicates':0}
    allowed={s['id']:s for s in sources}
    accepted=[];seen=set();unsupported=0;duplicates=0
    for it in items:
        s=allowed.get(it['ref'])
        # A full sentence is required here, so omitting a negation cannot create a new claim.
        if not s or not it['quote'].strip() or it['quote']!=s['text'] or (s['role']=='assistant' and it['kind']!='hypothesis'):
            unsupported+=1;continue
        if it['quote'] in seen:duplicates+=1;continue
        seen.add(it['quote']);accepted.append(it)
    return {'valid':True,'raw':items,'accepted':accepted,'unsupported':unsupported,'duplicates':duplicates}

def generation(context):
    cases=json.loads((ROOT/'generation-cases.json').read_text(encoding='utf8'))
    results=[]
    with Worker(PROFILE,'qwen') as w:
        for case in cases:
            sources=[s for s in case['sources'] if s['role']!='deleted' and not re.search(r'(?i)password\s*:',s['text'])]
            result={'id':case['id'],'task':case['task'],'expected':case['expected'],'context':context}
            if not sources:result.update(outcome='excluded-before-dispatch',metrics=None,assessment=assess('{"items":[]}',[]))
            else:
                packet=dict(task=case['task'],sources=sources,context=context,limit=160)
                response=w.request(packet,timeout=100)
                result.update(outcome='real-model',output=response['value'],metrics=response['metrics'],assessment=assess(response['value'],sources))
            results.append(result)
            save(RESULTS/('generation-'+str(context)+'.json'),dict(identity=w.identity,cases=results))
            print(case['id'],result['outcome'],flush=True)

def cancellation(engine,mode):
    with Worker(PROFILE,engine) as w:
        stop=threading.Event();signal=[]
        def interrupt():signal.append(time.perf_counter());stop.set()
        prompt={'id':'s1','role':'user','revision':1,'text':'The test chamber uses eighteen degrees. '*36}
        packet={'task':mode,'sources':[prompt],'context':2048,'limit':160} if engine=='qwen' else {'mode':'passage','texts':['Kiểm tra truy xuất hiệu năng. '*18]*32}
        timer=threading.Timer(.02,interrupt);timer.start()
        try:
            w.request(packet,timeout=30,cancel=stop)
            result={'outcome':'completed-before-cancel'}
        except TimeoutError:
            result={'outcome':'process-exited','signal_to_exit_ms':1000*(time.perf_counter()-signal[0]),'exit_code':w.proc.returncode}
        finally:timer.cancel();timer.join()
        save(RESULTS/('cancel-'+engine+'-'+mode+'.json'),result)

if __name__=='__main__':
    mode=sys.argv[1]
    if mode in ('e5','mini'):embeddings(mode)
    elif mode=='qwen':generation(int(sys.argv[2]))
    elif mode=='cancel':cancellation(sys.argv[2],sys.argv[3])
