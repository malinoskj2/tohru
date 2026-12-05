"""Exercise the motion review CLI with a fake Claude executable."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
AUTH_VARS = ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL")


class BlindReview(unittest.TestCase):
    def test_dry_run_skips_claude_and_review_strips_api_settings(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            (work / "package/review").mkdir(parents=True)
            claude = work / "claude"
            claude.write_text(
                f"#!{sys.executable}\n"
                "import json, os\n"
                "from pathlib import Path\n"
                f"keys = {(*AUTH_VARS, 'CLAUDE_CONFIG_DIR')!r}\n"
                "Path(os.environ['RECEIPT']).write_text(json.dumps({k: os.environ.get(k) for k in keys}))\n"
                "print(json.dumps({'clips': {'clip-A': {'verdict': 'no-faults'}}}))\n"
            )
            claude.chmod(0o700)
            receipt = work / "receipt.json"
            config = str(work / "subscription")
            env = dict.fromkeys(AUTH_VARS, "synthetic")
            env.update(PATH=str(work), CLAUDE_CONFIG_DIR=config, RECEIPT=str(receipt))
            command = [sys.executable, str(ROOT / "tools/verify/blind.py"), f"sample={work / 'package'}"]

            def run_review(output, *args):
                result = subprocess.run([*command, "--out", str(work / output), *args],
                                        env=env, check=True, capture_output=True, text=True, timeout=10)
                return json.loads(result.stdout)

            self.assertIn("blind", run_review("dry", "--dry-run"))
            self.assertFalse(receipt.exists())
            self.assertEqual(run_review("review"), {"sample": "no-faults"})
            self.assertEqual(json.loads(receipt.read_text()),
                             {**dict.fromkeys(AUTH_VARS), "CLAUDE_CONFIG_DIR": config})
