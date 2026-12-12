"""Windows admission and cooperative memory pressure shutdown for isolated CPU inference."""
import ctypes
from ctypes import wintypes
import os
import threading
import time
GIB=1024**3
RESERVE=8*GIB
# Includes libraries, weights and a bounded 768-token selection workload.
PEAK={ 'qwen3':10*GIB, 'qwen':int(7.5*GIB), 'e5':int(1.6*GIB), 'mini':GIB }
class Status(ctypes.Structure):
    _fields_=[('length',wintypes.DWORD),('load',wintypes.DWORD)]+[(name,ctypes.c_ulonglong) for name in
              ('total','available','commit_total','commit_available','virtual','virtual_available','extended')]
def available():
    state=Status();state.length=ctypes.sizeof(state)
    if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(state)):raise OSError('memory status unavailable')
    return state.available,state.commit_available
def admit(engine):
    ram,commit=available()
    if ram<RESERVE+PEAK[engine]+GIB//2 or commit<PEAK[engine]+GIB:
        raise MemoryError(f'{engine} deferred: available physical {ram} commit {commit}, planned peak {PEAK[engine]}, reserve {RESERVE}')
    return ram
def watchdog():
    samples=[available()[0]]
    def monitor():
        while True:
            try:
                physical,commit=available()
                samples[0]=min(samples[0],physical)
                if physical<RESERVE+GIB//2 or commit<GIB:os._exit(83)
            except OSError:os._exit(83)
            time.sleep(.04)
    threading.Thread(target=monitor,daemon=True).start()
    return samples
