"""Measure larger synthetic prefills with a fixed sixteen-token decode budget."""
from pathlib import Path
import json, sys
from transport import Worker

profile = Path.cwd().resolve()
assert profile.name == 'phase-8a-profile'
results = []
with Worker(profile, 'qwen') as worker:
    windows = [] if sys.argv[1:] == ["--contention-only"] else [(1024, 1, 790), (2048, 2, 875), (4096, 4, 890)]
    for window, parts, repeats in windows:
        sources = [dict(id=f's{i}', revision=1, role='user', text=' x' * repeats) for i in range(parts)]
        try:
            response = worker.request(dict(task='summarize', sources=sources, context=window, limit=16), timeout=120)
            results.append(dict(window=window, metrics=response['metrics']))
        except (TimeoutError, RuntimeError) as error:
            results.append(dict(window=window, error=type(error).__name__))
        (profile/'results/context-probe.json').write_text(json.dumps(results), encoding='utf8')

    # Force a short dispatch deadline and exercise the same worker's busy path.
    import threading, time
    packet = dict(task='summarize', sources=[dict(id='s1',revision=1,role='user',text=' x'*400)], context=1024, limit=32)
    outcome = {}
    def deadline():
        start=time.perf_counter()
        try: worker.request(packet,timeout=0.15)
        except TimeoutError:
            outcome.update(timeout_exit=worker.proc.returncode, elapsed_ms=1000*(time.perf_counter()-start))
    t=threading.Thread(target=deadline)
    t.start()
    until=time.monotonic()+1
    while not worker.lock.locked() and t.is_alive() and time.monotonic()<until: time.sleep(.001)
    if worker.lock.locked():
        try: worker.request(packet, timeout=0.1)
        except RuntimeError as err: outcome['busy_refused']=str(err)=='worker busy'
    t.join()
    (profile/'results/runtime-contention.json').write_text(json.dumps(outcome),encoding='utf8')
