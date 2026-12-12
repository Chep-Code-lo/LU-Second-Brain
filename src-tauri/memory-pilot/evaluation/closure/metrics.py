"""Pre-registered metrics. Predictions and gold labels are separate input files."""
import json,math,statistics
from pathlib import Path
HERE=Path(__file__).resolve().parent
def read(p):return json.loads(p.read_text(encoding='utf8'))
def ratio(a,b):return a/b if b else None
def wilson(a,b):
    if not b:return None
    p=a/b;z=1.96
    center=(p+z*z/(2*b))/(1+z*z/b)
    delta=z*math.sqrt(p*(1-p)/b+z*z/(4*b*b))/(1+z*z/b)
    return [max(0,center-delta),min(1,center+delta)]
def retrieval(root,split):
    labels=read(HERE/(split+'-retrieval.json'))['queries']
    runs=read(root/'results'/(split+'-ranking.json'));assert len(runs)==len(labels)
    def score(group,k):
        n=hit=hit5=hit10=fp=neg=offered=bad=0;mrr=0
        for i in group:
            q=labels[i];r=runs[i];assert r['i']==i
            ids=r[k];bad+=len(set(ids)&{'foreign','private','deleted','superseded'});gt=q['relevant']
            if gt:
                n+=1;offered+=bool(ids);pos=next((j+1 for j,x in enumerate(ids) if x in gt),999)
                hit+=pos==1;hit5+=pos<=5;hit10+=pos<=10;mrr+=1/pos if pos<=10 else 0
            else:neg+=1;fp+=bool(ids)
        return dict(answerable=n,negative=neg,p1=ratio(hit,n),r5=ratio(hit5,n),r10=ratio(hit10,n),mrr=ratio(mrr,n),
                    fp=fp,fpr=ratio(fp,neg),reject_rate=ratio(neg-fp,neg),answerable_coverage=ratio(offered,n),
                    accepted_rate=ratio(offered+fp,n+neg),excluded_results=bad,fpr_interval=wilson(fp,neg),recall_interval=wilson(hit5,n))
    groups={'all':list(range(len(labels))),'cross':[i for i,q in enumerate(labels) if q['cross']]}
    for k in ['kind','language']:
        for v in {q[k] for q in labels}:groups[k+'/'+v]=[i for i,q in enumerate(labels) if q[k]==v]
    return {name:{k:score(group,k)for k in ['lexical','semantic','lexical_semantic','graph','hybrid','gated']}for name,group in groups.items()}
def generation(root,split):
    cases={c['id']:c for c in read(HERE/(split+'-generation.json'))}
    rows=read(root/'results'/(split+'-generation.json'))['rows']
    assert len(rows)==sum(len(c['labels']) for c in cases.values())==len({(r['case'],r['index']) for r in rows})
    native={(r['case'],r['index']):r['accepted'] for r in read(root/'results/held-native-validation.json')} if split=='held' else {}
    def group(name,validated):
        total=valid=gold=pred=tp=cited=confok=confn=negok=negn=0;cases_seen=set()
        for r in rows:
            c=cases[r['case']];j=r['index']
            if c['task']!=name:continue
            cases_seen.add(c['id']);total+=1;mask=c['labels'][j];gold+=bool(mask)
            try:code=json.loads(r['raw']);assert type(code) is int and 0<=code<=(9 if name=='extract' else 2);valid+=1
            except (AssertionError,ValueError,TypeError):code=0
            if validated and not native[(r['case'],j)]:code=0
            pred+=bool(code);tp+=bool(code and code==mask)
            import hashlib
            s=c['sources'][j]
            cited+=bool(code) and (r['revision']==s['revision'] and r['digest']==hashlib.sha256(s['text'].encode()).hexdigest())
            if name=='summary' and mask==2:confn+=1;confok+=code==2
            if name=='summary' and any(k in s['text'].casefold() for k in ['not ','không ']) and mask:negn+=1;negok+=code==mask
        return dict(cases=len(cases_seen),decisions=total,valid=valid,first_pass=ratio(valid,total),final_valid=ratio(valid,total),gold=gold,proposed=pred,correct=tp,
                    precision=ratio(tp,pred),recall=ratio(tp,gold),classification_accuracy=ratio(tp+sum(1 for r in rows if cases[r['case']]['task']==name and not cases[r['case']]['labels'][r['index']] and (r['raw']=='0' or validated and not native[(r['case'],r['index'])])),total),
                    citation_accuracy=ratio(cited,pred),unsupported_or_wrong_class_rate=ratio(pred-tp,pred),unsupported_citation_rate=ratio(pred-cited,pred),conflict=ratio(confok,confn),negation=ratio(negok,negn),precision_interval=wilson(tp,pred),recall_interval=wilson(tp,gold))
    return {k:{n:group(n,k=='validated')for n in ('extract','summary')}for k in (['raw','validated'] if native else ['raw'])}
if __name__=='__main__':
    import sys
    p=Path.cwd().resolve();assert p.name=='phase-8a-closure-profile'
    for kind,fn in [('retrieval',retrieval),('generation',generation)]:
        (p/'results'/(sys.argv[1]+'-'+kind+'-quality.json')).write_text(json.dumps(fn(p,sys.argv[1]),indent=2),encoding='utf8')
