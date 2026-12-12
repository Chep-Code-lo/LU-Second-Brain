"""Local synthetic storage microbenchmark, independent of encoder quality."""
import os
os.environ.update(OPENBLAS_NUM_THREADS='1',OMP_NUM_THREADS='1',MKL_NUM_THREADS='1')
import json, math, sqlite3, time, threading
from pathlib import Path
import numpy as np, psutil
P=Path.cwd().resolve()
assert P.name=='phase-8a-closure-profile'
proc=psutil.Process()
def one(n):
    file=P/'data'/f'scale-{n}.sqlite'
    if file.exists():raise FileExistsError(file)
    db=sqlite3.connect(file)
    db.execute('CREATE TABLE vectors(owner INTEGER,scope INTEGER,encoder TEXT,id INTEGER,rev INTEGER,active INTEGER,vec BLOB,PRIMARY KEY(owner,scope,encoder,id)) WITHOUT ROWID')
    rng=np.random.default_rng(817)
    before=proc.memory_info().rss;peak=before
    for begin in range(0,n,256):
        v=rng.normal(size=(min(256,n-begin),384)).astype('<f4')
        v/=np.linalg.norm(v,axis=1,keepdims=True)
        db.executemany('INSERT INTO vectors VALUES(?,?,?,?,1,1,?)',[(1,1,'synthetic-v1',begin+i,row.tobytes()) for i,row in enumerate(v)])
        peak=max(peak,proc.memory_info().rss)
    db.execute("INSERT INTO vectors SELECT 2,2,encoder,id,rev,active,vec FROM vectors WHERE id=0")
    db.commit()
    def scan(encoder,stop=None):
        cursor=db.execute('SELECT id,vec FROM vectors WHERE owner=? AND scope=? AND encoder=? AND active=1',(1,1,encoder))
        best=[]
        while batch:=cursor.fetchmany(256):
            if stop and stop.is_set():raise InterruptedError
            values=np.frombuffer(b''.join(row[1] for row in batch),dtype='<f4').reshape(-1,384)
            scores=values@query
            best=sorted(best+[(float(s),r[0]) for s,r in zip(scores,batch)],key=lambda x:(-x[0],x[1]))[:10]
        return best
    query=rng.normal(size=384).astype('<f4');query/=np.linalg.norm(query)
    times=[]
    for _ in range(12):
        t=time.perf_counter();hits=scan('synthetic-v1');times.append(1000*(time.perf_counter()-t));assert len(hits)==10
        peak=max(peak,proc.memory_info().rss)
    top=hits[0][1];db.execute('update vectors set active=0,rev=rev+1 where id=? and owner=1',(top,));db.commit()
    assert not scan('different-encoder') and top not in [h[1] for h in scan('synthetic-v1')]
    stop=threading.Event();ack=[]
    def signal():ack.append(time.perf_counter());stop.set()
    timer=threading.Timer(.001,signal);timer.start()
    try:scan('synthetic-v1',stop);cancel=None
    except InterruptedError:cancel=(time.perf_counter()-ack[0])*1000
    timer.join();db.close()
    return dict(n=n,db_bytes=file.stat().st_size,top_k=10,n_scans=len(times),median_ms=float(np.median(times)),p95_ms=sorted(times)[math.ceil(.95*len(times))-1],sampled_rss_delta=peak-before,process_peak=proc.memory_info().peak_wset,cancel_ack_ms=cancel,revoked_result_count=0,wrong_encoder_count=0)
if __name__=='__main__':
    r=[]
    for n in (512,1000,10000,100000):
        r.append(one(n));(P/'results/scale.json').write_text(json.dumps(r),encoding='utf8')
