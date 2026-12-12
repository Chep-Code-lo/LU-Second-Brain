import sys,json
from pathlib import Path
root=Path.cwd().resolve();assert root.name=='phase-8a-final-profile'
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'closure'))
from cancel_trials import probe
engine=sys.argv[1]
matrix=[('before-spawn','cancel'),('digest','cancel'),('weights','foreground'),('prefill','revocation'),('generation','cancel')] if engine!='e5' else [('runtime','foreground'),('embedding','cancel'),('timeout','deadline')]
rows=[]
for stage,reason in matrix:
    r=probe(stage,engine,reason,1);rows.append(r)
    (root/'results'/('cancel-'+engine+'.json')).write_text(json.dumps(rows,indent=2))
    assert r['state']=='closed' and r['all_exited'] and r['outcome'] in ('PermissionError','TimeoutError') and r['ack_ms'] is not None and (stage=='before-spawn' or stage=='timeout' or stage in r['observed']),r
