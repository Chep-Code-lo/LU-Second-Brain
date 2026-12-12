"""Cancellation is measured from a live signal until process termination is observed."""
import json, sys, time, threading
from pathlib import Path
import psutil
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
from transport import Worker
from lifecycle import Lifecycle
P=Path.cwd().resolve()
assert P.name=='phase-8a-final-profile'
def probe(stage,engine,reason,attempt):
    job=Lifecycle();event=threading.Event(); grant=[True]; observed=[]; owned=[]; signal=[]; descendants=[]
    if stage=='before-spawn':event.set();signal.append(time.perf_counter())
    def monitor(name,pid):
        job.observe(name,pid)
        if name=='spawn':owned.append(psutil.Process(pid))
        observed.append(name)
        if name==stage and not signal:
            descendants.extend(owned[0].children(recursive=True))
            signal.append(time.perf_counter())
            if reason=='revocation':grant[0]=False
            else:event.set()
    props=dict(task='extract',sources=[dict(id='s1',revision=1,role='user',text='I prefer a violet notebook.')],context=1024,limit=128)
    outcome='unexpected-success';worker=None
    try:
        worker=Worker(P,engine,cancel=event,authorized=lambda:grant[0],observe=monitor,deadline=180)
        if stage=='embedding':worker.request(dict(mode='passage',texts=['A short synthetic passage. '*16]*32),cancel=event)
        elif stage in ('prefill','generation'):worker.request(props,cancel=event)
        elif stage=='timeout':
            signal.append(time.perf_counter()+.03)
            worker.request(props if engine=='qwen' else dict(mode='passage',texts=['an example '*24]*32),timeout=.03)
    except (PermissionError,TimeoutError) as exc:outcome=type(exc).__name__
    finally:
        if worker:worker.close()
    root_ack=time.perf_counter();state=job.settle();elapsed=time.perf_counter()
    return dict(target=stage,engine=engine,reason=reason,attempt=attempt,outcome=outcome,observed=observed,
                dispatched=stage in ('prefill','generation','embedding','timeout') and worker is not None,
                state=state,children=[name for _,name in job.children.values()],root_ack_ms=1000*(root_ack-signal[0]) if signal else None,pid_seen=len(owned),descendants_seen=len(descendants),all_exited=all(not p.is_running() for p in owned+descendants),
                ack_ms=1000*(elapsed-signal[0]) if signal else None)
if __name__=='__main__':
    matrix=[('before-spawn','e5','cancel',3),('spawn','e5','cancel',3),('digest','qwen','cancel',3),
            ('runtime','e5','foreground',3),('weights','e5','revocation',3),('weights','qwen','foreground',2),
            ('embedding','e5','cancel',3),('timeout','e5','deadline',3),('prefill','qwen','cancel',2),('generation','qwen','cancel',2)]
    rows=[]
    for stage,engine,why,n in matrix:
        for i in range(n):
            r=probe(stage,engine,why,i+1);rows.append(r)
            (P/'results/cancellation.json').write_text(json.dumps(rows),encoding='utf8')
            print(stage,engine,r['outcome'],r['ack_ms'],flush=True)
