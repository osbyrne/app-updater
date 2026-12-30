import ctypes
from pathlib import Path
import tempfile
import subprocess
import time
import unittest


class LockTest(unittest.TestCase):
    def test_detached_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            lib = Path(tmp) / 'bridge.dylib'
            subprocess.run(['clang', '-dynamiclib', 'c/bridge.c', 'c/vendor/monocypher/monocypher.c',
                            'c/vendor/monocypher/monocypher-ed25519.c', '-o', lib], check=True)
            spawn = ctypes.CDLL(str(lib)).mau_spawn_swap
            target = Path(tmp) / 'Demo.app'
            target.mkdir()
            def start(name):
                stage = Path(tmp) / name
                (stage / 'new.app').mkdir(parents=True, exist_ok=True)
                args = [b'sleep 1', bytes(stage), bytes(target)]
                return spawn(123, *(v for a in args for v in (a, len(a))))
            self.assertEqual(start('first'), 0)
            time.sleep(0.15)
            self.assertNotEqual(start('second'), 0)
            time.sleep(1.2)
            self.assertEqual(start('second'), 0)


if __name__ == '__main__':
    unittest.main()
