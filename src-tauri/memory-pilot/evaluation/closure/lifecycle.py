"""Observe only children of the pilot worker, wait for teardown before reporting cancellation."""
import time
import psutil

class Lifecycle:
    def __init__(self):
        self.root=None
        self.children={}
        self.state='starting'

    def observe(self,stage,pid):
        if stage=='spawn':
            self.root=psutil.Process(pid)
        if self.root is None or self.root.pid!=pid:
            raise RuntimeError('unbound worker')
        # The Popen handle belongs to the launcher; record descendants while its PID is still live.
        for process in self.root.children(recursive=True):
            try:self.children[(process.pid,process.create_time())]=(process,process.name())
            except psutil.NoSuchProcess:pass

    def settle(self,seconds=2.0):
        self.state='draining'
        processes=([self.root] if self.root else [])+[p for p,_ in self.children.values()]
        deadline=time.monotonic()+seconds
        while any(p.is_running() for p in processes) and time.monotonic()<deadline:
            time.sleep(.005)
        self.state='closed' if not any(p.is_running() for p in processes) else 'teardown-unverified'
        return self.state
