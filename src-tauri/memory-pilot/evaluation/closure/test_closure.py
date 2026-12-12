from pathlib import Path
import hashlib, json, sys, threading, unittest
from unittest.mock import patch
ROOT=Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parent))
from transport import Worker
import decoding
class Closure(unittest.TestCase):
    def test_pre_spawn_cancel_uses_no_process(self):
        stopped=threading.Event();stopped.set()
        with patch('transport.subprocess.Popen') as popen:
            with self.assertRaises(PermissionError):Worker(Path.cwd(),'e5',cancel=stopped)
            popen.assert_not_called()
    def test_expired_grant_uses_no_process(self):
        with patch('transport.subprocess.Popen') as popen:
            with self.assertRaises(PermissionError):Worker(Path.cwd(),'qwen',authorized=lambda:False)
            popen.assert_not_called()
    def test_scope_is_not_a_sampling_parameter(self):
        self.assertFalse(any(v in decoding.KINDS for v in ('owner','verified','authorization','execute')))
        self.assertEqual(len(set(decoding.KINDS)),10)
    def test_disjoint_reference_families(self):
        corpus=[json.loads((ROOT/(s+'-retrieval.json')).read_text(encoding='utf8')) for s in ('development','held')]
        families=[{q['family'] for q in c['queries']} for c in corpus]
        self.assertFalse(families[0]&families[1]);self.assertTrue(families[0] and families[1])
        for c in corpus:
            active={r['id'] for r in c['records'] if r['state']=='active'}
            for q in c['queries']:self.assertTrue(set(q['relevant'])<=active)
    def test_duplicate_evaluations_are_rejected_by_metric(self):
        import metrics,tempfile
        with tempfile.TemporaryDirectory(dir=Path.cwd()/'temp') as tmp:
            root=Path(tmp);(root/'results').mkdir()
            (root/'results/development-generation.json').write_text('{"rows":[]}')
            with self.assertRaises(AssertionError):metrics.generation(root,'development')
if __name__=='__main__':unittest.main(verbosity=2)
