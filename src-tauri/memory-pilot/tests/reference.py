"""Run with python -I -B. Redirect the reference storage host to an isolated synthetic run."""
from pathlib import Path
import json,os,sys,uuid
here=Path(__file__).resolve()
base=here.parents[4]
reference=base/'memory-lab'
profile=base/'phase-2c-profile'
assert reference.is_dir() and profile.is_dir()
sys.path.insert(0,str(reference))
def offline(event,args):
    if event.startswith('socket.') or event in ('subprocess.Popen','os.system','sqlite3.load_extension'): raise RuntimeError('offline')
sys.addaudithook(offline)
from src import storage
from src.repository import Repository
from src.contracts import Scope,Entry,Conflict,Quarantine
from src.legacy import migrate
from fixtures.authority import FixtureIssuer
from fixtures.v3 import envelope
storage.LAB=profile
(profile/'test-data').mkdir(exist_ok=True)
i=FixtureIssuer();s=Scope('project',project='alpha')
h=i.issue('account/a',s);importer=i.issue('account/a',s,{'migrate'},actor='legacy')
repo=Repository(uuid.uuid4().hex,i.verifier)
legacy=envelope()
result=migrate(repo,importer,legacy)
assert migrate(repo,importer,legacy)==result
repo.mark_verified(h,'p1',1,'user/review')
e=Entry('note','Bộ nhớ','Synthetic memory evidence','user/1',tags=('Việt Nam',))
repo.create(h,e)
snap_blocked=False
try:repo.backup(h)
except PermissionError:snap_blocked=True
from dataclasses import replace
repo.update(h,replace(e,content='Updated synthetic evidence',evidence='user/2'),1)
repo.add_source(h,'note',2,'doc/2')
expected={'migration':result,'search':[r['id'] for r in repo.search(h,'bo nho')],'history':[r['revision'] for r in repo.history(h,'note')],
          'version_sources':sorted(r['evidence'] for r in repo.sources(h,'note')),'sensitive_backup_denied':snap_blocked,'p1_status':repo.read(h,'p1')['status']}
repo.delete(h,'note',2); repo.rebuild(h)
expected['after_delete']=[r['id'] for r in repo.search(h,'bo nho')]
try:repo.create(h,e);raise AssertionError('resurrected')
except Conflict:expected['reimport_denied']=True
repo.close()
out=profile/'results'
(out/'shared-v3.json').write_text(json.dumps(legacy,ensure_ascii=False),'utf-8')
(out/'python-expected.json').write_text(json.dumps(expected,ensure_ascii=False,indent=2),'utf-8')
print(expected)
