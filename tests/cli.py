#!/usr/bin/env python3
"""Check the actual Bash frontend's argument boundary without a desktop session."""
import fcntl
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Cli(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="tohru-cli-")
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name)
        self.runtime = self.path / "native runtime"
        self.runtime.write_text("#!/usr/bin/env python3\nimport json,os,sys\nprint(json.dumps(sys.argv[1:]))\nsys.exit(int(os.environ.get('NATIVE_EXIT', '0')))\n")
        self.runtime.chmod(0o755)
        self.env = {**os.environ, "TOHRU_RUNTIME": str(self.runtime)}

    def invoke(self, *args, **env):
        return subprocess.run([str(ROOT / "bin/tohru"), *args], env={**self.env, **env}, text=True, capture_output=True)

    def test_anim_debug_sends_the_sheet_and_refuses_a_missing_one(self):
        shell = self.path / "shell"
        sheet = shell / "assistant/dragon/turn-sheet-b.webp"
        sheet.parent.mkdir(parents=True)
        sheet.write_bytes(b"")
        run = lambda: subprocess.run([str(ROOT / "tools/anim-debug"), "sheet-b-turn"], env={**self.env, "TOHRU_SHELL_DIR": str(shell)}, text=True, capture_output=True)
        result = run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), ["--say", "tohru", f"text ai_turn_request {sheet}", "emit assistant_dragon_turn"])
        sheet.unlink()
        result = run()
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("cannot find", result.stderr)

    def test_palette_route_is_closed_before_ipc(self):
        modes=['mocha','macchiato','rose_pine','nord','gruvbox','tokyo_night','dracula','everforest']
        for index,mode in enumerate(modes):
            result=self.invoke('config','set','appearance.palette',mode)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(json.loads(result.stdout),['--say','tohru','emit setting_palette '+str(index)])
        for invalid in ['Mocha','rose-pine','nord ','0','../other','nord;quit','']:
            result=self.invoke('config','set','appearance.palette',invalid)
            self.assertEqual(result.returncode,2)
            self.assertEqual(result.stdout,'')

    def test_voice_results_only_emit_correlated_desktop_event(self):
        chat = "12345678-1234-4234-8234-123456789abc"
        result = self.invoke("assistant", "voice-result", "--chat", chat, "--request", "orca:request", "--completion", "turn:final", "--", "Analyzed answer.")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), ["--say", "tohru", "text ai_voice_result_chat " + chat,
            "text ai_voice_result_request orca:request", "text ai_voice_result_completion turn:final",
            "text ai_voice_result_text Analyzed answer.", "emit assistant_voice_result"])
        # IPC acceptance alone does not deliver an event the receiving scene never registered.
        schema = (ROOT / "shell/assistant/state.plm").read_text()
        declared_events = set(re.findall(r"^\s*event\s+(\w+)\s*->", schema, re.MULTILINE))
        declared_text = set(re.findall(r"^\s*text\s+(\w+)\s*=", schema, re.MULTILINE))
        for command in json.loads(result.stdout)[2:]:
            kind, name, *_ = command.split(" ")
            self.assertIn(name, declared_events if kind == "emit" else declared_text)
        bad = self.invoke("assistant", "voice-result", "--chat", chat, "--request", "bad\nidentity", "--completion", "final", "--", "Answer")
        self.assertEqual(bad.returncode, 2)
        self.assertEqual(bad.stdout, "")

    def test_voice_task_boundary(self):
        chat = "12345678-1234-4234-8234-123456789abc"
        def update(kind="ack", sequence="1", task="workspace", message="I'll create that now."):
            return self.invoke("assistant", "voice-task", "--chat", chat, "--request", "orca:request",
                               "--task", task, "--sequence", sequence, "--kind", kind, "--", message)
        for kind in ("ack", "progress", "done", "failed", "cancelled"):
            result = update(kind)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), ["--say", "tohru", "text ai_voice_task_chat " + chat,
                "text ai_voice_task_request orca:request", "text ai_voice_task_id workspace",
                "text ai_voice_task_sequence 1", "text ai_voice_task_kind " + kind,
                "text ai_voice_task_text I'll create that now.", "emit assistant_voice_task"])
        for args in ({"kind": "commentary"}, {"kind": "chatter"}, {"sequence": "0"}, {"sequence": "2147483647"},
                     {"sequence": "01"}, {"task": "bad\nidentity"}, {"message": "x" * 321},
                     {"message": "bad\ntext"}, {"message": ""}):
            result = update(**args)
            self.assertEqual(result.returncode, 2, args)
            self.assertEqual(result.stdout, "")

    def test_portable_config_keys_route_to_native_schema(self):
        for key,value in [('appearance.font_text','Noto Sans'),('appearance.font_mono','DejaVu Sans Mono'),('wallpaper.enabled','true'),('idle.lock_seconds','600'),('assistant.voice_python','/opt/voice/bin/python'),('assistant.contextual_entrances','true'),('assistant.contextual_entrances','false'),('assistant.entrance_variant','auto'),('assistant.entrance_seed','12345'),('assistant.afk_enabled','true'),('assistant.afk_seed','17'),('assistant.afk_scene','wing_grooming')]:
            result=self.invoke('config','set',key,value)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(json.loads(result.stdout),['--say','tohru','text setting_key '+key,'text setting_value '+value,'emit setting_assistant'])

    def test_afk_status_reads_native_observation_without_starting_helpers(self):
        result=self.invoke('afk','status','--json')
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertEqual(json.loads(result.stdout),['--say','tohru','get ai_afk_status'])
        for args in (('afk',),('afk','start'),('afk','status'),('afk','status','--json','extra')):
            self.assertEqual(self.invoke(*args).returncode,2)

    def test_session_menu_routes_never_start_a_role(self):
        for action in ['open','close','toggle']:
            result=self.invoke('session',action)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(json.loads(result.stdout),['--say','tohru-session','emit menu_'+action])
        self.assertEqual(self.invoke('session','poweroff').returncode,2)
        result=self.invoke('routing-error')
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertEqual(json.loads(result.stdout),['--say','tohru','get routing_error'])

    def test_launcher_routes_never_start_a_role(self):
        for action in ['toggle','open','close']:
            result=self.invoke('launcher',action)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(json.loads(result.stdout),['--say','tohru-launcher','emit launcher_'+action])
        for args in [('launcher',),('launcher','show'),('launcher','open','extra'),('launcher','open;quit'),('launcher','toggle\nemit quit')]:
            with self.subTest(args=args):
                result=self.invoke(*args)
                self.assertEqual(result.returncode,2)
                self.assertEqual(result.stdout,'')
                self.assertIn('Usage: tohru launcher toggle|open|close',result.stderr)
        self.assertEqual(self.invoke('launcher','toggle',NATIVE_EXIT='1').returncode,1)

    def test_native_input_app_and_output_commands_reject_ambiguous_or_invalid_ids(self):
        for arguments, event in [
            (('audio','input','volume','up'),'audio_input_up'),
            (('audio','input','volume','down'),'audio_input_down'),
            (('audio','input','mute','toggle'),'audio_input_mute'),
            (('audio','input','select','0'),'audio_input_select 0'),
            (('audio','input','select','4294967295'),'audio_input_select 4294967295'),
            (('audio','output','select','0'),'audio_output_select 0'),
            (('audio','output','select','4294967295'),'audio_output_select 4294967295'),
            (('audio','app','7','volume','up'),'audio_app_up 7'),
            (('audio','app','7','volume','down'),'audio_app_down 7'),
            (('audio','app','7','mute','toggle'),'audio_app_mute 7'),
        ]:
            result=self.invoke(*arguments)
            self.assertEqual(result.returncode,0,result.stderr)
            self.assertEqual(json.loads(result.stdout),['--say','tohru','emit '+event])
        for value in ['-1','01','1.5','4294967296','1e2','99999999999999999999','0\nemit quit']:
            for arguments in [('audio','output','select',value),('audio','input','select',value),('audio','app',value,'mute','toggle')]:
                result=self.invoke(*arguments)
                self.assertEqual(result.returncode,2)
                self.assertEqual(result.stdout,'')


    def test_service_panel_routes_are_fixed_native_events(self):
        for panel in ['network', 'media', 'bluetooth', 'about', 'info']:
            for action in ['open', 'toggle']:
                with self.subTest(panel=panel, action=action):
                    result = self.invoke('panel', action, panel)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(json.loads(result.stdout), ['--say', 'tohru', 'emit '+panel+'_'+action])
        for panel in ['network;quit', 'bluetooth\nemit quit', 'unknown']:
            self.assertEqual(self.invoke('panel', 'open', panel).returncode, 2)

    def test_native_arguments(self):
        for args, expected in [
            (("settings", "close"), ["--say", "tohru-settings", "quit"]),
            (("panel", "open", "sound"), ["--say", "tohru", "emit sound_open_request"]),
            (("panel", "toggle", "sound"), ["--say", "tohru", "emit sound_toggle"]),
            (("panel", "open", "calendar"), ["--say", "tohru", "emit calendar_open"]),
            (("panel", "toggle", "calendar"), ["--say", "tohru", "emit calendar_toggle"]),
            (("panel", "open", "wallpaper"), ["--say", "tohru", "emit wall_open_request"]),
            (("panel", "toggle", "wallpaper"), ["--say", "tohru", "emit wall_toggle"]),
            (("panel", "close"), ["--say", "tohru", "emit panel_close"]),
            (("audio", "volume", "up"), ["--say", "tohru", "emit audio_step 1"]),
            (("audio", "volume", "down"), ["--say", "tohru", "emit audio_step -1"]),
            (("audio", "mute", "toggle"), ["--say", "tohru", "emit audio_mute"]),
            (("audio", "status", "--json"), ["--say", "tohru", "get audio_status"]),
            (("status", "--json"), ["--say", "tohru", "get settings_status"]),
            (("config", "reload"), ["--say", "tohru", "emit config_reload"]),
            (("notifications", "open"), ["--say", "tohru-notifications", "emit notices_center_open 0"]),
            (("notifications", "close"), ["--say", "tohru-notifications", "emit notices_center_close 0"]),
            (("notifications", "toggle"), ["--say", "tohru-notifications", "emit notices_center_toggle 0"]),
            (("notifications", "clear"), ["--say", "tohru-notifications", "emit notices_clear_all 0"]),
            (("notifications", "seen"), ["--say", "tohru-notifications", "emit notices_seen 0"]),
            (("panel", "open", "notifications"), ["--say", "tohru-notifications", "emit notices_center_open 0"]),
            (("panel", "toggle", "notifications"), ["--say", "tohru-notifications", "emit notices_center_toggle 0"]),
            (("panel", "open", "tray"), ["--say", "tohru", "emit tray_open_request"]),
            (("panel", "toggle", "tray"), ["--say", "tohru", "emit tray_overflow_toggle"]),
            (("notifications", "dnd", "off"), ["--say", "tohru-notifications", "emit notices_dnd 0"]),
            (("notifications", "dnd", "on"), ["--say", "tohru-notifications", "emit notices_dnd 1"]),
            (("notifications", "dnd", "toggle"), ["--say", "tohru-notifications", "emit notices_dnd 2"]),
            (("config", "set", "bar.mooncoil", "true"), ["--say", "tohru", "emit setting_mooncoil 1"]),
            (("config", "set", "bar.info_button", "true"), ["--say", "tohru", "emit setting_info_button 1"]),
            (("config", "set", "polkit.agent", "true"), ["--say", "tohru", "emit setting_polkit_agent 1"]),
            (("config", "set", "bar.about_button", "false"), ["--say", "tohru", "emit setting_about_button 0"]),
            (("config", "set", "appearance.corners", "false"), ["--say", "tohru", "emit setting_corners 0"]),
            (("config", "set", "appearance.corner_size", "1"), ["--say", "tohru", "emit setting_corner_size 1"]),
            (("config", "set", "appearance.corner_size", "100"), ["--say", "tohru", "emit setting_corner_size 100"]),
        ]:
            with self.subTest(args=args):
                result = self.invoke(*args)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), expected)

    def test_settings_open_raises_or_starts_its_own_process(self):
        result = self.invoke("settings", "open")
        self.assertEqual(result.returncode, 0, result.stderr)
        launched = self.path / "launched"
        starter = self.path / "settings run"
        starter.write_text(f"#!/usr/bin/env bash\nprintf '%s' \"$*\" > '{launched}'\n")
        starter.chmod(0o755)
        result = self.invoke("settings", "open", NATIVE_EXIT="1", TOHRU_SETTINGS_RUN=str(starter))
        self.assertEqual(result.returncode, 0, result.stderr)
        for _ in range(100):
            if launched.exists():
                break
            subprocess.run(["sleep", "0.05"])
        self.assertEqual(launched.read_text(), "")
        launched.unlink()
        self.invoke("settings", "open", TOHRU_SETTINGS_RUN=str(starter))
        subprocess.run(["sleep", "0.3"])
        self.assertFalse(launched.exists())

    def test_settings_open_takes_the_bars_managed_file(self):
        managed = self.path / "managed.toml"
        managed.write_text("[bar]\n")
        runtime = self.path / "answering runtime"
        runtime.write_text(
            "#!/usr/bin/env bash\n"
            "[[ $2 == tohru-settings ]] && exit 1\n"
            f"[[ $3 == 'get managed_config' ]] && printf '%s\\n' '{managed}'\n"
        )
        runtime.chmod(0o755)
        seen = self.path / "seen"
        starter = self.path / "settings run"
        starter.write_text(f"#!/usr/bin/env bash\nprintf '%s' \"$TOHRU_MANAGED_CONFIG\" > '{seen}'\n")
        starter.chmod(0o755)
        for given, expected in [("", str(managed)), ("/declared.toml", "/declared.toml")]:
            with self.subTest(given=given):
                result = self.invoke("settings", "open", TOHRU_RUNTIME=str(runtime), TOHRU_SETTINGS_RUN=str(starter), TOHRU_MANAGED_CONFIG=given)
                self.assertEqual(result.returncode, 0, result.stderr)
                for _ in range(100):
                    if seen.exists():
                        break
                    subprocess.run(["sleep", "0.05"])
                self.assertEqual(seen.read_text(), expected)
                seen.unlink()

    def test_output_is_literal_and_cannot_inject_commands(self):
        marker = self.path / "injected"
        value = f"$(touch {marker}) ; emit quit"
        result = self.invoke("config", "set", "bar.preferred_output", value)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), ["--say", "tohru", f"text output_request {value}", "emit setting_output"])
        self.assertFalse(marker.exists())
        self.assertEqual(json.loads(self.invoke("config", "set", "bar.preferred_output", "").stdout), ["--say", "tohru", "text output_request ", "emit setting_output"])
        self.assertEqual(self.invoke("config", "set", "bar.preferred_output", "DP-1\nemit quit").returncode, 2)

    def test_grammar_and_dropped_features_fail(self):
        for args in [
            ("settings",), ("settings", "toggle"), ("settings", "open", "extra"),
            ("audio",), ("audio", "volume", "up", "extra"),
            ("audio", "volume", "louder"), ("audio", "mute", "on"),
            ("audio", "status"), ("audio", "status", "--json", "extra"),
            ("status",), ("status", "--json", "extra"), ("config",),
            ("config", "reload", "extra"), ("config", "set", "bar.mooncoil", "yes"),
            ("config", "set", "unknown.key", "true"), ("assistant",),
            ("gaming",), ("dnd",), ("workspace", "select", "1"),
            ("notifications",), ("notifications", "seen", "extra"), ("notifications", "dnd"),
            ("notifications", "dnd", "maybe"), ("notifications", "dnd", "on", "extra"),
            ("screenshot", "region"), ("wallpaper", "open"),
            ("config", "set", "capture.save", "false"),
            ("settings-error", "extra"), ("help", "extra"),
        ]:
            with self.subTest(args=args):
                self.assertEqual(self.invoke(*args).returncode, 2)

    def test_native_failure_is_preserved(self):
        result = self.invoke("status", "--json", NATIVE_EXIT="1")
        self.assertEqual(result.returncode, 1)

    def test_corner_size_rejection_never_calls_native(self):
        for value in ("0", "101", "-1", "32.5", "01", "1e2", "100\nemit quit", "9999999999999999999999999"):
            with self.subTest(value=value):
                result = self.invoke("config", "set", "appearance.corner_size", value)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")


    def test_lock_style_route_is_closed_before_ipc(self):
        styles = ["still-glass", "ribbon-key", "flooded-monolith", "drifting-frost-veil", "unfolding-glass-capsule", "edge-glass-drawer", "horizon-meniscus", "refractive-typographic-lens", "corner-anchor", "bar-drop-curtain"]
        for index, style in enumerate(styles):
            result = self.invoke("config", "set", "lock.style", style)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), ["--say", "tohru", f"emit setting_lock_style {index}"])
        for invalid in ("Flooded-Monolith", "flooded_monolith", "plain", "0", "", "still-glass;quit", "still-glass\nemit quit"):
            with self.subTest(value=invalid):
                result = self.invoke("config", "set", "lock.style", invalid)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")

    def test_notifications_position_route_is_closed_before_ipc(self):
        for index, position in enumerate(["top-right", "bottom-right"]):
            result = self.invoke("config", "set", "notifications.position", position)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), ["--say", "tohru", f"emit setting_notifications_position {index}"])
        for invalid in ("top-left", "Top-Right", "bottom_right", "1", "", "top-right\nemit quit"):
            with self.subTest(value=invalid):
                result = self.invoke("config", "set", "notifications.position", invalid)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")

    def test_assistant_settings_are_text_requests_and_assistant_commands_reach_the_helper(self):
        for group in ('voice_models', 'semantic_models'):
            key = f'assistant.{group}.codex.model'
            result = self.invoke('config', 'set', key, 'gpt-6.2-sol')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('text setting_key ' + key, json.loads(result.stdout))
        result = self.invoke("config", "set", "assistant.models.codex.effort", "high")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), ["--say", "tohru", "text setting_key assistant.models.codex.effort",
                                                     "text setting_value high", "emit setting_assistant"])
        for key in ("assistant.vad_model", "assistant.asr_model", "assistant.turn_model", "assistant.tts_model", "assistant.kws_model"):
            result = self.invoke("config", "set", key, "/models/x")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)[2:4], [f"text setting_key {key}", "text setting_value /models/x"])
        for value in ("auto", "true", "false"):
            result = self.invoke("config", "set", "assistant.orca", value)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)[2:4], ["text setting_key assistant.orca", f"text setting_value {value}"])
        for key in ("assistant", "assistant.", "assistant.Voice", "assistant.voice;rm"):
            self.assertEqual(self.invoke("config", "set", key, "true").returncode, 2, key)
        helper = Path(self.directory.name) / "fake-assistant"
        helper.write_text("#!/bin/sh\nprintf '%s\\n' \"$@\"\n")
        helper.chmod(0o755)
        env = {"TOHRU_ASSISTANT": str(helper)}
        for args, expected in (
            (("memory", "list"), ["memory", "list"]),
            (("memory", "forget", "abcd1234"), ["memory", "forget", "abcd1234"]),
            (("export",), ["export"]),
            (("import", "a.json", "--replace", "--yes", "--only", "memory"), ["import", "a.json", "--replace", "--yes", "--only", "memory"]),
        ):
            result = self.invoke("assistant", *args, **env)
            self.assertEqual((result.returncode, result.stdout.split()), (0, expected), args)
        for args in (("memory", "forget", "../x"), ("memory", "wipe"), ("import",), ("chat",)):
            self.assertEqual(self.invoke("assistant", *args, **env).returncode, 2, args)
        for action in ("open", "close", "toggle"):
            self.assertEqual(json.loads(self.invoke("assistant", action).stdout), ["--say", "tohru", f"emit assistant_{action}"])
        shown = ["--say", "tohru", "text ai_show_request abcd1234", "emit assistant_open", "emit assistant_show_request"]
        self.assertEqual(json.loads(self.invoke("assistant", "show", "abcd1234").stdout), shown)
        self.assertEqual(json.loads(self.invoke("assistant", "show", TOHRU_CONVERSATION="abcd1234").stdout), shown)
        uuid = "4f71ebb6-db33-43e9-af8f-e5bc79a11077"
        self.assertEqual(json.loads(self.invoke("assistant", "show", uuid).stdout),
                         ["--say", "tohru", f"text ai_show_request {uuid}", "emit assistant_open", "emit assistant_show_request"])
        for args in (("open", "extra"), ("show",), ("show", "x; rm"), ("show", "abcd1234", "extra")):
            self.assertEqual(self.invoke("assistant", *args, TOHRU_CONVERSATION="").returncode, 2, args)

        notify_log = Path(self.directory.name) / "notify.log"
        notifier = Path(self.directory.name) / "fake-notify"
        notifier.write_text(f"#!/usr/bin/env bash\nprintf '%s|%s\\n' \"$1\" \"$2\" >> '{notify_log}'\n")
        notifier.chmod(0o755)
        alert = self.invoke("assistant", "alert", "--chat", uuid, "--speak", "--title", "Overnight", "Build finished",
                            TOHRU_NOTIFY_CMD=str(notifier))
        self.assertEqual(alert.returncode, 0, alert.stderr)
        self.assertEqual(json.loads(alert.stdout), [
            "--say", "tohru", f"text ai_alert_chat {uuid}", "text ai_alert_text Build finished", "emit assistant_alert 1",
        ])
        self.assertEqual(notify_log.read_text().strip(), "Overnight|Build finished")
        quiet = self.invoke("assistant", "alert", "Ready", TOHRU_NOTIFY_CMD=str(notifier))
        self.assertEqual(quiet.returncode, 0, quiet.stderr)
        self.assertEqual(json.loads(quiet.stdout), [
            "--say", "tohru", "text ai_alert_chat ", "text ai_alert_text Ready", "emit assistant_alert 0",
        ])
        needs_you = self.invoke("assistant", "alert", "--chat", uuid, "--speak", "--needs-you", "Can you review the result?",
                                TOHRU_NOTIFY_CMD=str(notifier))
        self.assertEqual(needs_you.returncode, 0, needs_you.stderr)
        self.assertEqual(json.loads(needs_you.stdout), [
            "--say", "tohru", f"text ai_alert_chat {uuid}", "text ai_alert_text Can you review the result?", "emit assistant_alert 2",
        ])
        self.assertEqual(self.invoke("assistant", "alert", "--needs-you", "Review this").returncode, 2)
        for bad in (("alert",), ("alert", "--chat", "../x", "hi"), ("alert", "--bogus", "hi"), ("alert", "line1\nline2")):
            self.assertEqual(self.invoke("assistant", *bad).returncode, 2, bad)

        orca_init = self.invoke("assistant", "orca", "init", "--bot", "Tohru", **env)
        self.assertEqual((orca_init.returncode, orca_init.stdout.split()), (0, ["orca", "init", "--bot", "Tohru"]))
        self.assertEqual(self.invoke("assistant", "orca", "bogus", **env).returncode, 2)
        for key, val in (("assistant.backend", "orca"), ("assistant.orca_bot", "Tohru"),
                         ("assistant.orca_voice_chat", "home"), ("assistant.orca_offline", "error"),
                         ("assistant.orca_needs_you_minutes", "5"), ("assistant.quick_voice_model", "claude-sonnet-5-5"),
                         ("assistant.quick_voice_effort", "low"), ("assistant.quick_voice_cache", "false"),
                         ("assistant.quick_voice_transport", "cli"), ("assistant.anthropic_key_file", "/run/key")):
            res = self.invoke("config", "set", key, val)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(json.loads(res.stdout)[2:4], [f"text setting_key {key}", f"text setting_value {val}"])

    def test_lock_runs_the_locker_and_takes_no_arguments(self):
        seen = self.path / "locked"
        locker = self.path / "locker"
        locker.write_text(f"#!/usr/bin/env bash\nprintf '%s' \"$#\" > '{seen}'\n")
        locker.chmod(0o755)
        self.assertEqual(self.invoke("lock", TOHRU_LOCK_RUN=str(locker)).returncode, 0)
        self.assertEqual(seen.read_text(), "0")
        seen.unlink()
        self.assertEqual(self.invoke("lock", "now", TOHRU_LOCK_RUN=str(locker)).returncode, 2)
        self.assertFalse(seen.exists())

    def test_avatar_set_and_clear_updates_face_and_rejects_bad_inputs(self):
        home = self.path / "home"
        home.mkdir()
        img = self.path / "avatar.png"
        img.write_bytes(b"\x89PNG\r\n\x1a\nfake")
        result = self.invoke("avatar", "set", str(img), HOME=str(home))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((home / ".face").read_bytes(), img.read_bytes())
        # Re-setting from ~/.face itself should succeed rather than failing with same-file copy.
        same = self.invoke("avatar", "set", str(home / ".face"), HOME=str(home))
        self.assertEqual(same.returncode, 0, same.stderr)
        cleared = self.invoke("avatar", "clear", HOME=str(home))
        self.assertEqual(cleared.returncode, 0, cleared.stderr)
        self.assertFalse((home / ".face").exists())
        for bad in (("avatar",), ("avatar", "set"), ("avatar", "set", str(self.path / "missing.png")), ("avatar", "clear", "extra")):
            with self.subTest(bad=bad):
                self.assertEqual(self.invoke(*bad, HOME=str(home)).returncode, 2)


class GreeterWrapper(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="tohru-greeter-")
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name)
        self.runs = self.path / "runs"
        self.runtime = self.path / "runtime"
        self.runtime.write_text(
            "#!/usr/bin/env python3\nimport os,sys\n"
            "a=sys.argv[1:]\n"
            "if a[0]=='--check': sys.exit(1 if a[1]==os.environ.get('CHECK_FAILS') else 0)\n"
            f"runs=open('{self.runs}','a+'); runs.seek(0); n=len(runs.readlines())\n"
            "runs.write(a[a.index('--scene')+1]+' '+os.environ.get('TOHRU_GREETER','')+'\\n'); runs.close()\n"
            "sys.exit(int(os.environ['EXITS'].split(',')[n]))\n"
        )
        self.runtime.chmod(0o755)
        self.env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(self.path),
            "TOHRU_RUNTIME": str(self.runtime),
            "TOHRU_GREETER_SCENE": "greeter.plm",
            "TOHRU_GREETER_PLAIN_SCENE": "plain.plm",
        }

    def run_greeter(self, **env):
        result = subprocess.run([str(ROOT / "bin/tohru-greeter")], env={**self.env, **env}, text=True, capture_output=True, timeout=30)
        return result, self.runs.read_text().split("\n")[:-1] if self.runs.exists() else []

    def test_host_observes_native_greeter_failure_even_if_compositor_exits_cleanly(self):
        marker=self.path/'tohru-greeter-status.test';marker.write_text('1\n')
        result,_=self.run_greeter(EXITS="1,7", XDG_RUNTIME_DIR=str(self.path), TOHRU_GREETER_EXIT_FILE=str(marker))
        self.assertEqual(result.returncode,7)
        self.assertEqual(marker.read_text(),'7\n')

    def test_styled_greeter_runs_with_authority_env(self):
        result, runs = self.run_greeter(EXITS="0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(runs, ["greeter.plm 1"])

    def test_failed_check_falls_back_to_plain(self):
        result, runs = self.run_greeter(EXITS="0", CHECK_FAILS="greeter.plm")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(runs, ["plain.plm 1"])
        self.assertIn("using the plain style", result.stderr)

    def test_styled_crash_falls_back_to_plain(self):
        result, runs = self.run_greeter(EXITS="1,0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(runs, ["greeter.plm 1", "plain.plm 1"])
        self.assertIn("retrying with plain style", result.stderr)


class LockWrapper(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="tohru-lock-")
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name)
        tools = self.path / "bin"
        tools.mkdir()
        # No busctl: the test never touches logind's LockedHint.
        for tool in ("bash", "flock", "sleep", "dirname", "readlink", "python3", "env", "cat", "sha256sum", "cut", "rm", "timeout"):
            found = shutil.which(tool)
            if found:
                (tools / tool).symlink_to(found)
        self.runs = self.path / "runs"
        self.runtime = self.path / "runtime"
        # Each launch logs its scene and takes the next exit status from EXITS; `--check` fails for CHECK_FAILS.
        self.runtime.write_text(
            "#!/usr/bin/env python3\nimport os,sys,signal\n"
            "a=sys.argv[1:]\n"
            "if a[0]=='--check': sys.exit(1 if a[1]==os.environ.get('CHECK_FAILS') else 0)\n"
            f"runs=open('{self.runs}','a+'); runs.seek(0); n=len(runs.readlines())\n"
            "runs.write(a[a.index('--scene')+1]+' '+os.environ.get('TOHRU_LOCKER','')+'\\n'); runs.close()\n"
            "if os.environ['TOHRU_LOCK_RECOVERY']=='1':\n"
            "    state=os.environ.get('RECOVERY_STATE','locked')\n"
            "    if state=='unlocked': sys.exit(0)\n"
            "    if state=='unavailable': sys.exit(76)\n"
            "code=os.environ['EXITS'].split(',')[n]\n"
            "if code=='kill': os.kill(os.getpid(), signal.SIGKILL)\n"
            "sys.exit(int(code))\n"
        )
        self.runtime.chmod(0o755)
        (self.path / "xdg").mkdir()
        wayland = self.path / "xdg" / "wayland-test"
        wayland.touch()
        instance = self.path / "xdg" / "hypr" / "private-hyprland"
        instance.mkdir(parents=True)
        (instance / "hyprland.lock").write_text(f"{os.getpid()}\nwayland-test\n")
        self.env = {"PATH": str(tools), "HOME": str(self.path), "XDG_RUNTIME_DIR": str(self.path / "xdg"), "WAYLAND_DISPLAY": wayland.name, "TOHRU_RUNTIME": str(self.runtime), "TOHRU_LOCK_SCENE": "styled.plm", "TOHRU_LOCK_PLAIN_SCENE": "plain.plm"}
        hyprctl = tools / "hyprctl"
        hyprctl.write_text(
            '#!/usr/bin/env bash\n'
            '[[ "$*" == "--instance private-hyprland locked" ]] || exit 2\n'
            'printf "%s\\n" "${COMPOSITOR_LOCK:-true}"\n'
        )
        hyprctl.chmod(0o755)

    def lock(self, **env):
        result = subprocess.run([str(ROOT / "bin/tohru-lock")], env={**self.env, **env}, text=True, capture_output=True, timeout=30)
        return result, self.runs.read_text().split("\n")[:-1] if self.runs.exists() else []

    def test_unlocking_ends_the_locker(self):
        result, runs = self.lock(EXITS="0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(runs, ["styled.plm 1"])

    def test_a_style_that_does_not_load_locks_with_the_plain_one(self):
        result, runs = self.lock(EXITS="0", CHECK_FAILS="styled.plm")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(runs, ["plain.plm 1"])
        self.assertIn("using the plain style", result.stderr)

    def test_a_crash_or_a_quit_while_locked_relaunches_the_plain_style(self):
        for exits in ("kill,0", "75,0", "1,kill,0"):
            with self.subTest(exits=exits):
                self.runs.unlink(missing_ok=True)
                result, runs = self.lock(EXITS=exits, HYPRLAND_INSTANCE_SIGNATURE="private-hyprland")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(runs, ["styled.plm 1"] + ["plain.plm 1"] * (len(exits.split(",")) - 1))
                self.assertIn("checking for a lock to recover", result.stderr)

    def test_an_unlocked_compositor_cancels_recovery(self):
        result, runs = self.lock(EXITS="75", RECOVERY_STATE="unlocked")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(runs, ["styled.plm 1", "plain.plm 1"])

    def test_recovery_does_not_depend_on_hyprland_ipc(self):
        (self.path / "bin" / "hyprctl").unlink()
        result, runs = self.lock(EXITS="75,0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(runs, ["styled.plm 1", "plain.plm 1"])

    def test_unavailable_compositor_state_has_a_distinct_exit_status(self):
        result, runs = self.lock(EXITS="75", RECOVERY_STATE="unavailable")
        self.assertEqual(result.returncode, 76, result.stderr)
        self.assertEqual(runs, ["styled.plm 1", "plain.plm 1"])

    def test_an_intentional_termination_does_not_relock(self):
        result, runs = self.lock(EXITS="143", HYPRLAND_INSTANCE_SIGNATURE="private-hyprland")
        self.assertEqual(result.returncode, 143, result.stderr)
        self.assertEqual(runs, ["styled.plm 1"])

    def test_a_refusal_from_the_compositor_is_not_retried(self):
        result, runs = self.lock(EXITS="3")
        self.assertEqual(result.returncode, 3)
        self.assertEqual(runs, ["styled.plm 1"])

    def test_one_locker_at_a_time(self):
        if not (self.path / "bin" / "flock").exists():
            self.skipTest("flock (util-linux) is not on PATH")
        with open(self.path / "xdg" / ("tohru-lock-"+__import__("hashlib").sha256(b"wayland-test\0").hexdigest()[:16]+".lock"), "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            result, runs = self.lock(EXITS="0")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(runs, [])

    def test_running_tells_whether_a_locker_runs_without_starting_one(self):
        env = {**self.env, "COMPOSITOR_LOCK": "false"}
        result = subprocess.run([str(ROOT / "bin/tohru-lock"), "--running"], env=env, timeout=10)
        self.assertEqual(result.returncode, 1)
        self.assertFalse(self.runs.exists())

    def test_recovery_probe_queries_only_the_matching_wayland_session(self):
        command = [str(ROOT / "bin/tohru-lock"), "--compositor-lock-state"]
        for value in ("true", "false"):
            with self.subTest(value=value):
                result = subprocess.run(command, env={**self.env, "COMPOSITOR_LOCK": value},
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual((result.returncode, result.stdout), (0, value + "\n"))
        result = subprocess.run(command, env={**self.env, "WAYLAND_DISPLAY": "other-display"},
                                capture_output=True, text=True, timeout=10)
        self.assertEqual((result.returncode, result.stdout), (1, ""))

    def test_recovery_probe_skips_unusable_matching_records(self):
        for name, pid in (("a-dead", 2147483647), ("b-reused-pid", os.getpid())):
            stale = self.path / "xdg" / "hypr" / name
            stale.mkdir()
            (stale / "hyprland.lock").write_text(f"{pid}\nwayland-test\n")
        command = [str(ROOT / "bin/tohru-lock"), "--compositor-lock-state"]
        result = subprocess.run(command, env=self.env, capture_output=True, text=True, timeout=5)
        self.assertEqual((result.returncode, result.stdout), (0, "true\n"))

    def test_recovery_probe_bounds_a_compositor_that_ignores_term(self):
        hyprctl = self.path / "bin" / "hyprctl"
        hyprctl.write_text("#!/usr/bin/env bash\ntrap '' TERM\nexec sleep 20\n")
        command = [str(ROOT / "bin/tohru-lock"), "--compositor-lock-state"]
        result = subprocess.run(command, env=self.env, capture_output=True, text=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")

    def test_without_required_flock_it_reports_failure_before_lock_start(self):
        (self.path / "bin" / "flock").unlink(missing_ok=True)
        result, runs = self.lock(EXITS="0")
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(runs, [])
        self.assertIn("flock", result.stderr)

if __name__ == "__main__":
    unittest.main()
