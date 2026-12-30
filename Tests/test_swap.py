"""Run on macOS in a logged-in session, with disposable background apps only."""
import pathlib
import plistlib
import subprocess
import tempfile
import unittest
import uuid

Path = pathlib.Path
SCRIPT = (Path(__file__).resolve().parents[1] / "src/stage.blood").read_text().split('r#"', 1)[1].split('"#', 1)[0]


class Swap(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.target = self.root / "Test app.app"
        self.stage = self.root / "swap.new"
        self.new = self.stage / "new.app"
        for bundle in (self.target, self.new):
            (bundle / "Contents/MacOS").mkdir(parents=True)
        (self.target / "original").touch()

    def run_swap(self, opener):
        return subprocess.run(["/bin/sh", "-c", SCRIPT, "swap", "999999", self.stage,
                               self.target, opener], timeout=30).returncode

    def test_interrupted_before_exchange(self):
        def identity(path):
            return f"{path.stat().st_dev}:{path.stat().st_ino}"
        (self.stage / "transaction").write_text(f"{identity(self.target)}\n{identity(self.new)}\n{self.target}\n")
        subprocess.run(["/bin/sh", "-c", SCRIPT, "swap", "recover", self.root, self.target], check=True)
        self.assertTrue((self.target / "original").exists())
        self.assertFalse(self.stage.exists())

    def test_real_launch(self):
        src = self.root / "probe.swift"
        src.write_text("""import AppKit
let app = NSApplication.shared
Timer.scheduledTimer(withTimeInterval: 12, repeats: false) { _ in NSApp.terminate(nil) }
app.run()
""")
        subprocess.run(["swiftc", src, "-o", self.new / "Contents/MacOS/Probe"], check=True)
        (self.new / "Contents/Info.plist").write_bytes(plistlib.dumps(dict(
            CFBundleIdentifier="test.swap." + uuid.uuid4().hex,
            CFBundleExecutable="Probe", CFBundlePackageType="APPL", LSUIElement=True)))
        self.assertEqual(self.run_swap("/usr/bin/open"), 0)
        self.assertFalse((self.target / "original").exists())
        self.assertFalse(self.stage.exists())


if __name__ == "__main__":
    unittest.main()
