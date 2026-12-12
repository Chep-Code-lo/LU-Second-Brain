"""Framed stdin/stdout transport for the offline evaluation process."""
from pathlib import Path
import json, os, queue, subprocess, sys, threading, time

MODELS={'mini':'sentence-transformers/all-MiniLM-L6-v2','e5':'intfloat/multilingual-e5-small','qwen':'Qwen/Qwen2.5-1.5B-Instruct','qwen3':'Qwen/Qwen3-4B-Instruct-2507'}
ROOT=Path(__file__).resolve().parent
class Worker:
    def __init__(self, profile, engine, *, cancel=None, authorized=lambda:True, observe=None, deadline=120):
        self.profile=Path(profile).resolve(strict=True)
        if self.profile.name!='phase-8a-final-profile' or engine not in MODELS:
            raise ValueError('unsupported profile or model')
        self.authorized=authorized
        self.observe=observe
        self.init_cancel=cancel
        self.closed=False
        if (cancel and cancel.is_set()) or not authorized():
            raise PermissionError('worker initialization cancelled')
        from final.resources import admit
        self.ram_before=admit(engine)
        self.engine=engine
        self.responses=queue.Queue(2)
        self.lock=threading.Lock()
        env={k:os.environ[k] for k in ('SystemRoot','WINDIR','SystemDrive','COMSPEC','PATHEXT','PROCESSOR_ARCHITECTURE','NUMBER_OF_PROCESSORS') if k in os.environ}
        env.update(PATH=os.pathsep.join([str(Path(sys.executable).parent),str(Path(env['WINDIR'])/'System32')]),HF_HUB_OFFLINE='1',TRANSFORMERS_OFFLINE='1',HF_HUB_DISABLE_TELEMETRY='1',DO_NOT_TRACK='1',TOKENIZERS_PARALLELISM='false',CUDA_VISIBLE_DEVICES='-1',OMP_NUM_THREADS='4',MKL_NUM_THREADS='4',OPENBLAS_NUM_THREADS='1',USE_TF='0',USE_FLAX='0',TORCH_COMPILE_DISABLE='1')
        for key,leaf in [('USERPROFILE','home'),('HOME','home'),('TEMP','temp'),('TMP','temp'),('APPDATA','appdata'),('LOCALAPPDATA','local'),('HF_HOME','cache'),('XDG_CACHE_HOME','cache'),('TORCH_HOME','cache'),('TORCHINDUCTOR_CACHE_DIR','cache')]:
            env[key]=str(self.profile/leaf)
        if observe:env['LU_CLOSURE_PROGRESS']='1'
        self.log=(self.profile/'results'/('worker-'+engine+'.log')).open('ab')
        self.proc=subprocess.Popen([sys.executable,'-I','-S','-B',str(ROOT/'worker.py'),engine],cwd=self.profile,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=self.log,creationflags=subprocess.CREATE_NO_WINDOW)
        threading.Thread(target=self._reader,daemon=True).start()
        try:
            if observe:observe('spawn',self.proc.pid)
            self.identity=self._receive(deadline,cancel)
            spec=json.loads((ROOT/'model-identities.json').read_text())[MODELS[engine]]
            if self.identity.get('ready')!=MODELS[engine] or self.identity.get('revision')!=spec['revision']:raise RuntimeError('runtime identity mismatch')
        except BaseException:
            self.close()
            raise
    def _reader(self):
        try:
            while line:=self.proc.stdout.readline(2000000):
                self.responses.put(json.loads(line))
        finally:self.responses.put(None)
    def _receive(self,seconds,cancel):
        end=time.monotonic()+seconds
        while True:
            if not self.authorized() or (self.init_cancel and self.init_cancel.is_set()) or (cancel and cancel.is_set()) or time.monotonic()>=end:
                self.close()
                raise TimeoutError('worker stopped')
            try:msg=self.responses.get(timeout=.015)
            except queue.Empty:continue
            if msg is None or 'error' in msg:raise RuntimeError('worker unavailable: '+str(msg))
            if self.observe and 'stage' in msg:
                self.observe(msg['stage'],self.proc.pid)
                continue
            if not self.authorized() or (cancel and cancel.is_set()) or (self.init_cancel and self.init_cancel.is_set()):
                self.close()
                raise TimeoutError('grant cancelled')
            return msg
    def request(self,packet,timeout=65,cancel=None):
        if not self.lock.acquire(blocking=False):raise RuntimeError('worker busy')
        try:
            if self.closed or not self.authorized() or (cancel and cancel.is_set()) or (self.init_cancel and self.init_cancel.is_set()):
                self.close();raise PermissionError('worker grant unavailable')
            body=(json.dumps(packet,ensure_ascii=False)+'\n').encode()
            if len(body)>99000:raise ValueError('request too large')
            self.proc.stdin.write(body);self.proc.stdin.flush()
            return self._receive(timeout,cancel)
        finally:self.lock.release()
    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=10)
        self.closed=True
        self.log.close()
    def __enter__(self):return self
    def __exit__(self,*_):self.close()
