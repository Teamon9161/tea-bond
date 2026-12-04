"""Run WindPy integration cases in isolation from process-global Rust caches."""
import subprocess
import sys
import unittest
from pathlib import Path


class DownloadIntegrationTests(unittest.TestCase):
    def test_offline_download_suite(self):
        result = subprocess.run(
            [sys.executable, str(Path(__file__).with_name("download_cases.py")), "-v"],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
