"""Summarize observed native search and CPU model metrics without invoking models."""
import json, math, statistics
from pathlib import Path
root = Path(__file__).resolve().parent
profile = Path.cwd().resolve()
assert profile.name == 'phase-8a-profile'
out = profile/'results'
def load(path):
    return json.loads(path.read_text(encoding='utf8'))
def quant(values, fraction):
    values=sorted(values)
    return values[max(0,math.ceil(len(values)*fraction)-1)]
def group(rows):
    latency=[r['elapsed_ms'] for r in rows]
    return dict(n=len(rows),median_ms=statistics.median(latency),p95_ms=quant(latency,.95),
                peak_process_mib=max(r['peak_rss_bytes'] for r in rows)/2**20,
                mean_logical_cores=sum(r['cpu_seconds'] for r in rows)/(sum(latency)/1000),
                median_ttft_ms=statistics.median(r['ttft_ms'] for r in rows) if rows[0]['ttft_ms'] is not None else None,
                median_output_tokens_per_second=statistics.median(r['generated_tokens_per_s'] for r in rows) if rows[0]['output_tokens'] else None)
generation=load(out/'generation-1024.json')
table={}
for task in ['extract','summarize','answer','entity','relationship']:
    rows=[c['metrics'] for c in generation['cases'] if c['task']==task and c['metrics']]
    if rows: table[task]=group(rows)
for enc in ['mini','e5']:
    data=load(out/(enc+'-embedding.json'))
    table[enc]=group(data['batches'])
    table[enc]['cold_ms']=data['identity']['cold_ms']
table['extract']['cold_ms']=generation['identity']['cold_ms']
native=load(out/'native-retrieval.json')
ms=[r['exact_ms'] for r in native['rows']]
table['exact_search']=dict(n=len(ms),median_ms=statistics.median(ms),p95_ms=quant(ms,.95),
                     vector_count=native['vector_count'],sqlite_vector_payload=native['index_payload_bytes'])
corpus=load(root/'corpus.json')
for engine in ['mini','e5']:
    data=load(profile/'evaluation'/(engine+'-vectors.json'))
    scores=[]
    for i,q in enumerate(corpus['queries']):
        if q['split']!='held' or not q['cross'] or not q['relevant']:continue
        ranks=sorted(((sum(a*b for a,b in zip(data['queries'][i],v)),k) for k,v in data['records'].items()),key=lambda pair:(-pair[0],pair[1]))
        scores.append(len(set(q['relevant']) & {k for _,k in ranks[:5]})/len(q['relevant']))
    table[engine]['cross_language_unthresholded_recall5']=statistics.mean(scores)
(out/'resources.json').write_text(json.dumps(table,indent=2),encoding='utf8')
