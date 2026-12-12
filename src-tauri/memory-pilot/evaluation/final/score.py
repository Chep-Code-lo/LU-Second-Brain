"""Metrics are evaluated on emitted evidence/choices, never on a model's self-assessment."""
import json,sys,math,statistics
from pathlib import Path
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent/'closure'))
from metrics import wilson
def read(path):return json.loads(path.read_text(encoding='utf8'))
def frac(a,n):
    return dict(hit=a,n=n,rate=(a/n if n else None),ci95=wilson(a,n))
def retrieval(root,split):
    queries=read(HERE/(split+'.json'))['queries']
    rows=read(root/'results'/('final-'+split+'-ranking.json'))
    assert len(queries)==len(rows)
    def ids(packet):return [v.get('chunk',v.get('memory')) for v in packet['untrusted_evidence']]
    def summarize(pairs):
        n=neg=fp=tp=correct=offered=0
        hits={k:0 for k in ('candidate','reranked','eligible','control','context')}
        for q,p in pairs:
            gold=set(q['relevant']);n+=bool(gold);neg+=not gold
            for k in hits:
                order=ids(p[k]) if k in ('context','control') else p[k]
                hits[k]+=bool(gold.intersection(order[:5]))
            actual=ids(p['context']);fp+=bool(not gold and actual)
            tp+=bool(gold and p['decision']=='supported');correct+=len(gold.intersection(actual));offered+=len(actual)
        return {**{k:frac(a,n) for k,a in hits.items()},'false_accept':frac(fp,neg),'answerability_sensitivity':frac(tp,n),
                'context_precision':frac(correct,offered),'negative_count':neg}
    pairs=list(zip(queries,rows))
    out={'all':summarize(pairs),'cross':summarize([(q,r) for q,r in pairs if q['cross']])}
    for group in ('kind','language'):
        for label in sorted(set(q[group] for q in queries)):out[group+'/'+label]=summarize([(q,r) for q,r in pairs if q[group]==label])
    times=[t['wall_ms'] for t in read(root/'results'/('encode-'+split+'.json'))['times'] if t['stage']=='queries']
    assert len(times)==len(rows)
    def desc(ns):
        ns=sorted(ns);return {'median_ms':statistics.median(ns),'p95_ms':ns[math.ceil(.95*len(ns))-1]}
    out['timing']={name:desc([row['timing_us'][i]/1000 for row in rows]) for i,name in enumerate(['candidate','hydrate_and_rerank','gate_and_pack','native'])}
    out['timing']['embed_single_query']=desc(times)
    out['timing']['paired_embed_plus_native']=desc([t+row['timing_us'][3]/1000 for t,row in zip(times,rows)])
    return out
def generator(root,model):
    cases=read(HERE.parent/'closure/held-generation.json')
    rows=read(root/'results'/('generate-'+model+'.json'))['rows']
    outputs={(r['case'],r['index']):r for r in rows}
    assert len(outputs)==len(rows)==sum(len(c['labels']) for c in cases)
    decisions={(r['case'],r['index']):r for r in read(root/'results'/(model+'-validated.json'))}
    out={}
    for phase in ('raw','validated'):
        for task in ('extract','summary'):
            n=valid=tp=pred=gold=0
            for c in cases:
                if c['task']!=task:continue
                for i,label in enumerate(c['labels']):
                    n+=1;key=(c['id'],i);v=json.loads(outputs[key]['raw'])
                    assert type(v) is int and 0<=v<=(9 if task=='extract' else 2)
                    valid+=1;gold+=bool(label)
                    if phase=='validated' and not decisions[key]['accepted']:v=0
                    pred+=bool(v);tp+=bool(v) and v==label
            out[phase+'/'+task]=dict(precision=frac(tp,pred),recall=frac(tp,gold),valid=frac(valid,n))
    return out
if __name__=='__main__':
    root=Path.cwd().resolve();assert root.name=='phase-8a-final-profile'
    fn,key=sys.argv[1:]
    data={'retrieval':retrieval,'generator':generator}[fn](root,key)
    (root/'results'/(fn+'-'+key+'.json')).write_text(json.dumps(data,indent=2))
