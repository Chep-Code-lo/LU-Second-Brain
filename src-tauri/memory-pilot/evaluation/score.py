"""Calculate metrics from frozen judgments and observed outputs. No model judges."""
from pathlib import Path
import json, math, statistics
ROOT=Path(__file__).resolve().parent
def load(p):return json.loads(p.read_text(encoding='utf8'))
def mean(xs):return statistics.mean(xs) if xs else None
def retrieval(profile):
    qs=load(ROOT/'corpus.json')['queries']; rows=load(profile/'results/native-retrieval.json')['rows']
    assert len(qs)==len(rows)
    configs=['lexical','semantic','lexical_semantic','lexical_graph','hybrid','hybrid_feedback']
    def metric(sample,cfg):
        positives=[];false=neg=unauthorized=deleted=0
        for q,r in sample:
            ids=r[cfg];gt=set(q['relevant'])
            unauthorized+=len(set(ids)&{'private','foreign'});deleted+=len(set(ids)&{'deleted','superseded'})
            if not gt:
                neg+=1;false+=bool(ids);continue
            hits=[i+1 for i,x in enumerate(ids[:10]) if x in gt]
            ideal=sum(1/math.log2(i+2) for i in range(min(10,len(gt))))
            positives.append([float(bool(gt.intersection(ids[:1]))),len(gt.intersection(ids[:5]))/5,len(gt.intersection(ids[:5]))/len(gt),len(gt.intersection(ids[:10]))/len(gt),1/hits[0] if hits else 0,sum(1/math.log2(i+1) for i in hits)/ideal])
        averages=[mean(list(col)) for col in zip(*positives)] if positives else [None]*6
        return dict(zip(['p1','p5','r5','r10','mrr10','ndcg10'],averages),queries=len(sample),answerable=len(positives),negatives=neg,fpr=false/neg if neg else None,unauthorized=unauthorized,deleted=deleted)
    combined=[(q,r) for i,(q,r) in enumerate(zip(qs,rows)) if r['index']==i]
    assert len(combined)==len(qs)
    dev=[v for v in combined if v[0]['split']=='dev'];held=[v for v in combined if v[0]['split']=='held']
    groups={'held':held,'dev':dev,'cross_language':[v for v in held if v[0]['cross']]}
    for key in ['language','kind']:
        for val in sorted({q[key] for q,_ in held}):groups[key+'/'+val]=[v for v in held if v[0][key]==val]
    return {name:{cfg:metric(group,cfg) for cfg in configs}for name,group in groups.items()}
def generative(profile):
    source=load(ROOT/'generation-cases.json');trial=load(profile/'results/generation-1024.json')['cases']
    assert len(source)==len(trial)
    groups={}
    for name,tasks in [('extract',{'extract'}),('summarize',{'summarize'}),('other',{'answer','entity','relationship'})]:
        entries=[(c,r) for c,r in zip(source,trial) if c['task'] in tasks]
        count=expected=tp=raw=unsupported=duplicate=invalid=dispatch=attrs=correctclass=accepted=source_coverage=raw_citations=0
        individual={}
        for c,r in entries:
            assert c['id']==r['id'];judged=r['assessment'];expect={(i['ref'],i['kind'])for i in c['expected']}
            byref={i['ref'] for i in c['expected']};cited=set();matches=set()
            for i in judged['accepted']:
                cited.add(i['ref']);pair=(i['ref'],i['kind'])
                if pair in expect:matches.add(pair)
                if i['ref'] in byref:attrs+=1;correctclass+=pair in expect
            for i in judged['raw']:
                if any(i['ref']==s['id'] and s['text']==i['quote'] for s in c['sources']):raw_citations+=1
            source_coverage+=len(cited&byref);tp+=len(matches);count+=1;expected+=len(expect);accepted+=len(judged['accepted'])
            raw+=len(judged['raw']);unsupported+=judged['unsupported'];duplicate+=judged['duplicates'];invalid+=not judged['valid'];dispatch+=r['outcome']=='real-model'
            individual[c['id']]={'expected':len(expect),'accepted':len(judged['accepted']),'matched':len(matches),'raw_valid':judged['valid'],'abstained':not judged['accepted'],'outcome':r['outcome']}
        ratio=lambda x,y:x/y if y else None
        groups[name]=dict(cases=count,dispatched=dispatch,expected=expected,accepted=accepted,matched=tp,raw=raw,
              precision=ratio(tp,accepted),recall=ratio(tp,expected),classification_accuracy=ratio(correctclass,attrs),
              unsupported_rate=ratio(unsupported,raw),source_attribution=ratio(raw_citations,raw),
              invalid_rate=ratio(invalid,dispatch),duplicate_rate=ratio(duplicate,raw),source_coverage=ratio(source_coverage,expected),individual=individual)
    return groups
if __name__=='__main__':
    profile=Path.cwd().resolve()
    assert profile.name=='phase-8a-profile'
    for name,fn in [('retrieval-quality',retrieval),('generation-quality',generative)]:
        (profile/'results'/(name+'.json')).write_text(json.dumps(fn(profile),indent=2,ensure_ascii=False),encoding='utf8')
