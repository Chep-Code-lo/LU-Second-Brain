"""Offline tests for the data-only worker boundary and pre-registered evaluation."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import worker
from run_models import assess
from transport import Worker

class Contracts(unittest.TestCase):
    def test_identity_requires_exact_allowed_file_set_and_digest(self):
        with tempfile.TemporaryDirectory(dir=Path.cwd()/'temp') as temp:
            root = Path(temp)
            file = root/'fixture'
            file.write_bytes(b'synthetic')
            spec = {'files':[{'name':'fixture','size':9,'sha256':hashlib.sha256(b'synthetic').hexdigest()}]}
            with patch.object(worker, 'ENGINE', 'e5', create=True):
                worker.verify(root, spec)
                (root/'extra').write_bytes(b'x')
                with self.assertRaises(ValueError):
                    worker.verify(root, spec)
                (root/'extra').unlink()
                file.write_bytes(b'Synthetic')
                with self.assertRaises(ValueError):
                    worker.verify(root, spec)

    def test_local_transport_rejects_unregistered_destination(self):
        with self.assertRaises((ValueError, RuntimeError, AssertionError)):
            Worker(Path.cwd(), 'https://unavailable.invalid')

    def test_dispatch_events_denied_without_opening_socket(self):
        for event in ('socket.connect','socket.getaddrinfo','socket.sendto','subprocess.Popen','os.system'):
            with self.subTest(event=event), self.assertRaises(PermissionError):
                worker.deny(event, ())
        worker.deny('json.parse', ())

    def test_unsupported_claim_and_assistant_fact(self):
        src = [{'id':'s1','role':'assistant','text':'It may rain.'}]
        for kind, quote in [('fact','It may rain.'), ('hypothesis','It will rain.')]:
            out=assess(json.dumps({'items':[dict(kind=kind,ref='s1',quote=quote)]}),src)
            self.assertEqual((out['unsupported'],out['accepted']), (1,[]))
        out=assess(json.dumps({'items':[dict(kind='hypothesis',ref='s1',quote='It may rain.')]}),src)
        self.assertEqual(len(out['accepted']),1)

    def test_split_and_excluded_sources(self):
        corpus=json.loads((Path(__file__).parent/'corpus.json').read_text(encoding='utf8'))
        safe={r['id'] for r in corpus['records'] if r['state']=='active'}
        held={i for q in corpus['queries'] if q['split']=='held' for i in q['relevant']}
        dev={i for q in corpus['queries'] if q['split']=='dev' for i in q['relevant']}
        self.assertTrue(dev and held)
        self.assertFalse(held & dev)
        self.assertTrue((held|dev)<=safe)
        self.assertGreaterEqual(sum(q['split']=='held' for q in corpus['queries']),200)

if __name__=='__main__':
    unittest.main(verbosity=2)
