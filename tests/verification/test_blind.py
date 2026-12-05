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
    def setUp(self):
        self.work = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.work / "package/review").mkdir(parents=True)
        claude = self.work / "claude"
        claude.write_text(
            f"#!{sys.executable}\n"
            "import json, os, sys\n"
            "from pathlib import Path\n"
            f"keys = {(*AUTH_VARS, 'CLAUDE_CONFIG_DIR')!r}\n"
            "receipt = {'env': {k: os.environ.get(k) for k in keys}, 'argv': sys.argv[1:]}\n"
            "Path(os.environ['RECEIPT']).write_text(json.dumps(receipt))\n"
            "print(json.dumps({'clips': {'clip-A': {'verdict': 'no-faults'}}}))\n"
        )
        claude.chmod(0o700)
        self.receipt = self.work / "receipt.json"
        self.env = dict.fromkeys(AUTH_VARS, "synthetic")
        self.env.update(PATH=str(self.work), HOME=str(self.work / "home"),
                        CLAUDE_CONFIG_DIR=str(self.work / "subscription"), RECEIPT=str(self.receipt))

    def run_review(self, output, *args):
        return subprocess.run(
            [sys.executable, str(ROOT / "tools/verify/blind.py"), f"sample={self.work / 'package'}",
             "--out", str(self.work / output), *args],
            env=self.env, capture_output=True, text=True, timeout=10,
        )

    def test_dry_run_skips_claude_and_review_strips_api_settings(self):
        config = Path(self.env["CLAUDE_CONFIG_DIR"])
        config.mkdir()
        (config / "settings.json").write_text(json.dumps({"env": {"CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1"}}))
        dry_run = self.run_review("dry", "--dry-run")
        self.assertEqual(dry_run.returncode, 0, dry_run.stderr)
        self.assertIn("blind", json.loads(dry_run.stdout))
        self.assertFalse(self.receipt.exists())
        review = self.run_review("review")
        self.assertEqual(review.returncode, 0, review.stderr)
        self.assertEqual(json.loads(review.stdout), {"sample": "no-faults"})
        self.assertEqual(json.loads(self.receipt.read_text())["env"],
                         {**dict.fromkeys(AUTH_VARS), "CLAUDE_CONFIG_DIR": self.env["CLAUDE_CONFIG_DIR"]})

    def test_review_launches_claude_with_user_settings_only(self):
        project = self.work / "review/reviewer/.claude"
        project.mkdir(parents=True)
        (project / "settings.json").write_text(json.dumps({"env": {"ANTHROPIC_BASE_URL": "synthetic-value"}}))
        (project / "settings.local.json").write_text(json.dumps({"apiKeyHelper": "synthetic-value"}))
        review = self.run_review("review")
        self.assertEqual(review.returncode, 0, review.stderr)
        argv = json.loads(self.receipt.read_text())["argv"]
        self.assertIn(("--setting-sources", "user"), zip(argv, argv[1:]))

    def assert_refuses(self, output, path, settings, setting):
        path.parent.mkdir(parents=True)
        path.write_text(json.dumps(settings))
        review = self.run_review(output)
        self.assertNotEqual(review.returncode, 0, review.stdout)
        self.assertIn(str(path), review.stderr)
        self.assertIn(setting, review.stderr)
        self.assertNotIn("synthetic-value", review.stderr)
        self.assertFalse(self.receipt.exists())
        self.assertFalse((self.work / output / "reviewer/PROMPT.md").exists())

    def test_user_settings_with_an_api_key_are_rejected(self):
        path = Path(self.env["CLAUDE_CONFIG_DIR"]) / "settings.json"
        self.assert_refuses("review", path, {"env": {"ANTHROPIC_API_KEY": "synthetic-value"}},
                            "env.ANTHROPIC_API_KEY")
        dry_run = self.run_review("dry", "--dry-run")
        self.assertEqual(dry_run.returncode, 0, dry_run.stderr)
        self.assertFalse(self.receipt.exists())

    def test_default_user_settings_with_an_auth_token_are_rejected(self):
        self.env.pop("CLAUDE_CONFIG_DIR")
        path = Path(self.env["HOME"]) / ".claude/settings.json"
        self.assert_refuses("review", path, {"env": {"ANTHROPIC_AUTH_TOKEN": "synthetic-value"}},
                            "env.ANTHROPIC_AUTH_TOKEN")

    def test_user_settings_with_a_base_url_are_rejected(self):
        path = Path(self.env["CLAUDE_CONFIG_DIR"]) / "settings.json"
        self.assert_refuses("review", path, {"env": {"ANTHROPIC_BASE_URL": "synthetic-value"}},
                            "env.ANTHROPIC_BASE_URL")

    def test_user_settings_with_a_key_helper_are_rejected(self):
        path = Path(self.env["CLAUDE_CONFIG_DIR"]) / "settings.json"
        self.assert_refuses("review", path, {"apiKeyHelper": "synthetic-value"}, "apiKeyHelper")
