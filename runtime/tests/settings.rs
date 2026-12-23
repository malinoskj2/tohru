use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use tohru_shell::settings::{Cli, Key, LockStyle, Origin, Owner, Palette, Value};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "tohru-settings-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn user(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    fn managed(&self) -> PathBuf {
        self.0.join("managed.toml")
    }

    fn owner(&self) -> Owner {
        Owner::load(self.user(), Some(self.managed())).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn afk_defaults_validation_and_managed_replay_preferences() {
    let files = Fixture::new();
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert_eq!(
        owner.get(Key::AssistantAfkEnabled).value,
        Value::Bool(false)
    );
    assert_eq!(
        owner.get(Key::AssistantAfkIdleSeconds).value,
        Value::Integer(300)
    );
    assert_eq!(
        owner.get(Key::AssistantAfkProbability).value,
        Value::Integer(50)
    );
    assert_eq!(
        owner.get(Key::AssistantAfkSeed).value,
        Value::Text(String::new())
    );
    for (key, value) in [
        (Key::AssistantAfkEnabled, Value::Integer(1)),
        (Key::AssistantAfkIdleSeconds, Value::Integer(0)),
        (Key::AssistantAfkIdleSeconds, Value::Integer(86401)),
        (Key::AssistantAfkProbability, Value::Integer(101)),
        (Key::AssistantAfkSeed, Value::Integer(42)),
        (Key::AssistantAfkSeed, Value::Text("-1".into())),
        (Key::AssistantAfkSeed, Value::Text("2147483647".into())),
        (Key::AssistantAfkScene, Value::Text("unknown".into())),
        (
            Key::AssistantAfkScenes,
            Value::Text("screen_window,unknown".into()),
        ),
    ] {
        assert!(owner.set(key, value).is_err(), "{}", key.name());
    }
    owner
        .set(Key::AssistantAfkSeed, Value::Text("2147483646".into()))
        .unwrap();
    owner
        .set(
            Key::AssistantAfkScenes,
            Value::Text("screen_window,wing_grooming".into()),
        )
        .unwrap();
    assert_eq!(
        Owner::load(files.user(), None)
            .unwrap()
            .get(Key::AssistantAfkSeed)
            .value,
        Value::Text("2147483646".into())
    );
    fs::write(files.managed(), "[assistant]\nafk_enabled = false\n").unwrap();
    let mut managed = files.owner();
    managed
        .set(Key::AssistantAfkEnabled, Value::Bool(true))
        .unwrap();
    managed.reload().unwrap();
    assert!(managed.get(Key::AssistantAfkEnabled).runtime_override);
    assert_eq!(
        files.owner().get(Key::AssistantAfkEnabled).value,
        Value::Bool(false)
    );
}

#[test]
fn corner_size_bounds_atomic_reload_and_restart() {
    let files = Fixture::new();
    fs::write(
        files.user(),
        "# retained\n[appearance]\nfuture_key = 'kept'\n",
    )
    .unwrap();
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert_eq!(owner.get(Key::CornerSize).value, Value::Integer(32));
    for invalid in [
        Value::Integer(0),
        Value::Integer(101),
        Value::Bool(true),
        Value::Text("32".into()),
    ] {
        let before = fs::read(files.user()).unwrap();
        assert!(owner.set(Key::CornerSize, invalid).is_err());
        assert_eq!(fs::read(files.user()).unwrap(), before);
        assert_eq!(owner.get(Key::CornerSize).value, Value::Integer(32));
    }
    owner.set(Key::CornerSize, Value::Integer(100)).unwrap();
    let restarted = Owner::load(files.user(), None).unwrap();
    assert_eq!(restarted.get(Key::CornerSize).value, Value::Integer(100));
    let written = fs::read_to_string(files.user()).unwrap();
    assert!(written.contains("# retained") && written.contains("future_key = 'kept'"));
    fs::write(files.user(), "[appearance]\ncorner_size = 100.5\n").unwrap();
    assert!(owner.reload().is_err());
    assert_eq!(owner.get(Key::CornerSize).value, Value::Integer(100));
    fs::write(files.user(), written).unwrap();
    fs::write(files.managed(), "[appearance]\ncorner_size = 1\n").unwrap();
    let mut managed = files.owner();
    managed.set(Key::CornerSize, Value::Integer(80)).unwrap();
    managed.reload().unwrap();
    assert_eq!(managed.get(Key::CornerSize).value, Value::Integer(80));
    assert!(managed.get(Key::CornerSize).runtime_override);
    assert_eq!(files.owner().get(Key::CornerSize).value, Value::Integer(1));
}

#[test]
fn precedence_reload_and_restart() {
    let files = Fixture::new();
    fs::write(
        files.user(),
        "[bar]\nmooncoil = true\npreferred_output = 'DP-1'\n",
    )
    .unwrap();
    fs::write(files.managed(), "[bar]\nmooncoil = false\n").unwrap();
    let mut owner = files.owner();
    assert_eq!(owner.get(Key::Corners).origin, Origin::Default);
    assert_eq!(owner.get(Key::PreferredOutput).origin, Origin::User);
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Nix);
    owner.set(Key::Mooncoil, Value::Bool(true)).unwrap();
    owner.reload().unwrap();
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Runtime);
    assert!(owner.get(Key::Mooncoil).managed);
    assert!(owner.get(Key::Mooncoil).runtime_override);
    assert_eq!(owner.get(Key::Mooncoil).value, Value::Bool(true));
    assert_eq!(
        fs::read_to_string(files.managed()).unwrap(),
        "[bar]\nmooncoil = false\n"
    );
    // A separate OS process loads Nix values, never the parent's override.
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "restart_child", "--nocapture"])
        .env("TOHRU_TEST_RESTART_DIR", &files.0)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn restart_child() {
    let Some(path) = std::env::var_os("TOHRU_TEST_RESTART_DIR") else {
        return;
    };
    let path = PathBuf::from(path);
    let owner = Owner::load(path.join("config.toml"), Some(path.join("managed.toml"))).unwrap();
    assert_eq!(owner.get(Key::Mooncoil).value, Value::Bool(false));
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Nix);
}

#[test]
fn unmanaged_writes_preserve_future_keys_comments_and_external_edits() {
    let files = Fixture::new();
    let mut owner = Owner::load(files.user(), None).unwrap();
    fs::write(
        files.user(),
        "# keep this comment\n[future]\nvalue = [1,2,3]\n[bar]\npreferred_output = 'HDMI-A-1'\n",
    )
    .unwrap();
    owner.set(Key::Mooncoil, Value::Bool(true)).unwrap();
    let written = fs::read_to_string(files.user()).unwrap();
    assert!(written.contains("# keep this comment"));
    assert!(written.contains("value = [1,2,3]"));
    let restarted = Owner::load(files.user(), None).unwrap();
    assert_eq!(restarted.get(Key::Mooncoil).value, Value::Bool(true));
    assert_eq!(
        restarted.get(Key::PreferredOutput).value,
        Value::Text("HDMI-A-1".into())
    );
}

#[test]
fn invalid_reload_is_atomic_and_does_not_discard_override() {
    let files = Fixture::new();
    fs::write(files.user(), "[bar]\npreferred_output = 'DP-1'\n").unwrap();
    fs::write(files.managed(), "[bar]\nmooncoil = false\n").unwrap();
    let mut owner = files.owner();
    owner.set(Key::Mooncoil, Value::Bool(true)).unwrap();
    fs::write(files.user(), "[bar]\npreferred_output = 'DP-2'\n").unwrap();
    fs::write(files.managed(), "[appearance]\ncorners = 'invalid'\n").unwrap();
    assert!(owner.reload().is_err());
    assert_eq!(
        owner.get(Key::PreferredOutput).value,
        Value::Text("DP-1".into())
    );
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Runtime);
    fs::write(files.managed(), "[bar]\nmooncoil = false\n").unwrap();
    owner.reload().unwrap();
    assert_eq!(
        owner.get(Key::PreferredOutput).value,
        Value::Text("DP-2".into())
    );
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Runtime);
}

#[test]
fn invalid_values_and_failed_writes_do_not_apply() {
    let files = Fixture::new();
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert!(owner.set(Key::Mooncoil, Value::Text("bad".into())).is_err());
    assert!(
        owner
            .set(Key::PreferredOutput, Value::Text("bad\noutput".into()))
            .is_err()
    );
    fs::create_dir(files.user()).unwrap();
    assert!(owner.set(Key::Mooncoil, Value::Bool(true)).is_err());
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Default);
}

#[cfg(unix)]
#[test]
fn symlink_to_managed_is_never_rewritten() {
    let files = Fixture::new();
    fs::write(files.managed(), "[bar]\nmooncoil = false\n").unwrap();
    std::os::unix::fs::symlink(files.managed(), files.user()).unwrap();
    assert!(Owner::load(files.user(), Some(files.managed())).is_err());
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert!(owner.set(Key::Mooncoil, Value::Bool(true)).is_err());
    assert_eq!(
        fs::read_to_string(files.managed()).unwrap(),
        "[bar]\nmooncoil = false\n"
    );
}

#[test]
fn oversized_and_missing_managed_files_are_errors() {
    let files = Fixture::new();
    assert!(Owner::load(files.user(), Some(files.managed())).is_err());
    fs::write(files.user(), "#".repeat(1024 * 1024 + 1)).unwrap();
    assert!(Owner::load(files.user(), None).is_err());
}

#[test]
fn serialized_size_limit_rejects_growth_without_changing_disk_or_memory() {
    let files = Fixture::new();
    let original = format!("#{}\n", "x".repeat(1024 * 1024 - 2));
    fs::write(files.user(), &original).unwrap();
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert!(matches!(
        owner.set(Key::Mooncoil, Value::Bool(true)),
        Err(tohru_shell::settings::Error::TooLarge(_))
    ));
    assert_eq!(fs::read_to_string(files.user()).unwrap(), original);
    assert_eq!(owner.get(Key::Mooncoil).origin, Origin::Default);
    assert_eq!(owner.get(Key::Mooncoil).value, Value::Bool(false));
    let restarted = Owner::load(files.user(), None).unwrap();
    assert_eq!(restarted.get(Key::Mooncoil).value, Value::Bool(false));
    assert_eq!(fs::read_dir(&files.0).unwrap().count(), 1);

    // An edit whose resulting document is exactly at the limit remains usable.
    let suffix = "[bar]\nmooncoil = true\n";
    let prefix = format!("#{}\n", "x".repeat(1024 * 1024 - suffix.len() - 2));
    fs::write(files.user(), &prefix).unwrap();
    let mut owner = Owner::load(files.user(), None).unwrap();
    owner.set(Key::Mooncoil, Value::Bool(true)).unwrap();
    assert_eq!(fs::metadata(files.user()).unwrap().len(), 1024 * 1024);
    let restarted = Owner::load(files.user(), None).unwrap();
    assert_eq!(restarted.get(Key::Mooncoil).value, Value::Bool(true));
}

#[test]
fn palette_is_typed_canonical_and_restartable() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(
        owner.get(Key::Palette).value,
        Value::Palette(Palette::Mocha)
    );
    for palette in Palette::ALL {
        let parsed = Key::Palette.parse_text(palette.name()).unwrap();
        assert_eq!(parsed, Value::Palette(palette));
        owner.set(Key::Palette, parsed.clone()).unwrap();
        assert_eq!(files.owner().get(Key::Palette).value, parsed);
    }
    for bad in ["rose-pine", "Mocha", ""] {
        assert!(Key::Palette.parse_text(bad).is_err());
    }
    let disk = fs::read(files.user()).unwrap();
    assert!(owner.set(Key::Palette, Value::Text("nord".into())).is_err());
    assert_eq!(fs::read(files.user()).unwrap(), disk);
}

#[test]
fn related_managed_proposals_never_half_persist() {
    use std::collections::BTreeMap;
    let files = Fixture::new();
    fs::write(files.managed(), "[appearance]\npalette='mocha'\n").unwrap();
    fs::write(files.user(), "# retained\n[appearance]\ncorner_size=40\n").unwrap();
    let mut owner = files.owner();
    let disk = fs::read(files.user()).unwrap();
    let proposal = BTreeMap::from([
        (Key::CornerSize, Value::Integer(64)),
        (Key::Palette, Value::Palette(Palette::Nord)),
    ]);
    let mut invalid = proposal.clone();
    invalid.insert(Key::Mooncoil, Value::Text("yes".into()));
    assert!(owner.set_many(invalid).is_err());
    assert_eq!(owner.get(Key::CornerSize).value, Value::Integer(40));
    assert!(matches!(
        owner.set_many(proposal.clone()).unwrap(),
        tohru_shell::settings::SetOutcome::RuntimeOverride
    ));
    owner.reload().unwrap();
    for (key, value) in proposal {
        assert_eq!(owner.get(key).value, value);
        assert!(owner.get(key).runtime_override);
    }
    assert_eq!(fs::read(files.user()).unwrap(), disk);
    let restarted = files.owner();
    assert_eq!(restarted.get(Key::CornerSize).value, Value::Integer(40));
    assert_eq!(
        restarted.get(Key::Palette).value,
        Value::Palette(Palette::Mocha)
    );
}

#[test]
fn writable_batch_commits_together_and_rejects_partial_growth() {
    use std::collections::BTreeMap;
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    fs::write(files.user(), "# keep\n[appearance]\nfuture='kept'\n").unwrap();
    let mut owner = files.owner();
    let proposal = BTreeMap::from([
        (Key::Mooncoil, Value::Bool(true)),
        (Key::CornerSize, Value::Integer(48)),
        (Key::Palette, Value::Palette(Palette::Nord)),
    ]);
    owner.set_many(proposal.clone()).unwrap();
    let restarted = files.owner();
    for (key, value) in &proposal {
        assert_eq!(&restarted.get(*key).value, value);
    }
    let disk = fs::read_to_string(files.user()).unwrap();
    assert!(disk.contains("# keep") && disk.contains("future='kept'"));
    assert!(owner.set_many(BTreeMap::new()).is_err());
    let original = format!("#{}\n", "x".repeat(1024 * 1024 - 2));
    fs::write(files.user(), &original).unwrap();
    let mut rejected = proposal.clone();
    rejected.insert(Key::Palette, Value::Palette(Palette::Mocha));
    rejected.insert(Key::PreferredOutput, Value::Text("DP-9".into()));
    assert!(matches!(
        owner.set_many(rejected),
        Err(tohru_shell::settings::Error::TooLarge(_))
    ));
    assert_eq!(fs::read_to_string(files.user()).unwrap(), original);
    for (key, value) in &proposal {
        assert_eq!(&owner.get(*key).value, value);
    }
    assert_eq!(fs::read_dir(&files.0).unwrap().count(), 2);
    fs::write(files.user(), "[appearance]\npalette='invalid'\n").unwrap();
    assert!(owner.reload().is_err());
    for (key, value) in proposal {
        assert_eq!(owner.get(key).value, value);
    }
}

#[test]
fn lock_style_defaults_to_flooded_monolith_and_round_trips() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    let setting = owner.get(Key::LockStyle);
    assert_eq!(setting.value, Value::LockStyle(LockStyle::FloodedMonolith));
    assert_eq!(setting.origin, Origin::Default);
    assert!(owner.warnings().is_empty());
    let names: Vec<_> = LockStyle::ALL.iter().map(|style| style.name()).collect();
    assert_eq!(
        names,
        [
            "still-glass",
            "ribbon-key",
            "flooded-monolith",
            "drifting-frost-veil",
            "unfolding-glass-capsule",
            "edge-glass-drawer",
            "horizon-meniscus",
            "refractive-typographic-lens",
            "corner-anchor",
            "bar-drop-curtain",
        ]
    );
    for style in LockStyle::ALL {
        let parsed = Key::LockStyle.parse_text(style.name()).unwrap();
        owner.set(Key::LockStyle, parsed.clone()).unwrap();
        assert_eq!(files.owner().get(Key::LockStyle).value, parsed);
    }
    assert!(
        fs::read_to_string(files.user())
            .unwrap()
            .contains("[lock]\nstyle = \"bar-drop-curtain\"")
    );
    for bad in ["Flooded-Monolith", "flooded_monolith", "plain", ""] {
        assert!(Key::LockStyle.parse_text(bad).is_err());
    }
}

#[test]
fn unknown_lock_style_warns_and_uses_the_default_without_failing_the_load() {
    let files = Fixture::new();
    fs::write(files.managed(), "[lock]\nstyle = 7\n").unwrap();
    fs::write(
        files.user(),
        "[lock]\nstyle = \"aurora\"\n[appearance]\npalette = \"nord\"\n",
    )
    .unwrap();
    let owner = files.owner();
    assert_eq!(
        owner.get(Key::LockStyle).value,
        Value::LockStyle(LockStyle::FloodedMonolith)
    );
    assert_eq!(owner.get(Key::LockStyle).origin, Origin::Default);
    assert_eq!(owner.get(Key::Palette).value, Value::Palette(Palette::Nord));
    let warnings = owner.warnings();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("\"aurora\"") && w.contains("flooded-monolith"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("managed.toml") && w.contains('7'))
    );

    fs::write(files.managed(), "[lock]\nstyle = \"corner-anchor\"\n").unwrap();
    let owner = files.owner();
    assert_eq!(
        owner.get(Key::LockStyle).value,
        Value::LockStyle(LockStyle::CornerAnchor)
    );
    assert_eq!(owner.get(Key::LockStyle).origin, Origin::Nix);
    assert_eq!(owner.warnings().len(), 1);
}

#[test]
fn notifications_position_defaults_to_top_right_and_round_trips() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    let setting = owner.get(Key::NotificationsPosition);
    assert_eq!(setting.value, Value::Text("top-right".into()));
    assert_eq!(setting.origin, Origin::Default);
    for position in ["bottom-right", "top-right"] {
        let parsed = Key::NotificationsPosition.parse_text(position).unwrap();
        owner
            .set(Key::NotificationsPosition, parsed.clone())
            .unwrap();
        assert_eq!(files.owner().get(Key::NotificationsPosition).value, parsed);
    }
    assert!(
        fs::read_to_string(files.user())
            .unwrap()
            .contains("[notifications]\nposition = \"top-right\"")
    );
    for bad in ["top-left", "Top-Right", "bottom_right", ""] {
        let before = fs::read(files.user()).unwrap();
        assert!(
            owner
                .set(Key::NotificationsPosition, Value::Text(bad.into()))
                .is_err()
        );
        assert_eq!(fs::read(files.user()).unwrap(), before);
    }
    fs::write(files.user(), "[notifications]\nposition = \"left\"\n").unwrap();
    assert!(Owner::load(files.user(), Some(files.managed())).is_err());
    fs::write(
        files.managed(),
        "[notifications]\nposition = \"bottom-right\"\n",
    )
    .unwrap();
    fs::write(files.user(), "").unwrap();
    let owner = files.owner();
    assert_eq!(
        owner.get(Key::NotificationsPosition).value,
        Value::Text("bottom-right".into())
    );
    assert_eq!(owner.get(Key::NotificationsPosition).origin, Origin::Nix);
}

#[test]
fn assistant_settings_default_to_voice_off_without_models_and_validate() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(owner.get(Key::AssistantVoice).value, Value::Bool(false));
    assert_eq!(owner.get(Key::AssistantVoice).origin, Origin::Default);
    assert_eq!(
        owner.get(Key::AssistantProvider).value,
        Value::Text(String::new())
    );
    for key in [
        Key::AssistantVadModel,
        Key::AssistantAsrModel,
        Key::AssistantTurnModel,
        Key::AssistantTtsModel,
        Key::AssistantKwsModel,
    ] {
        assert_eq!(owner.get(key).value, Value::Text(String::new()));
    }
    assert!(Key::parse("assistant.voice_models").is_err());
    assert_eq!(
        owner.get(Key::AssistantTtsEngine).value,
        Value::Text("kokoro".into())
    );
    assert_eq!(
        owner.get(Key::AssistantTtsVoice).value,
        Value::Text("en-us+f3".into())
    );
    assert_eq!(owner.get(Key::AssistantTtsSpeed).value, Value::Integer(100));
    assert_eq!(owner.get(Key::AssistantTtsPitch).value, Value::Integer(3));
    owner.set(Key::AssistantVoice, Value::Bool(false)).unwrap();
    owner
        .set(Key::AssistantProvider, Value::Text("codex".into()))
        .unwrap();
    owner
        .set(Key::AssistantTtsPitch, Value::Integer(-12))
        .unwrap();
    owner
        .set(
            Key::AssistantAsrModel,
            Value::Text("/models/sherpa-onnx-streaming-zipformer-en-2023-06-21".into()),
        )
        .unwrap();
    let restarted = files.owner();
    assert_eq!(restarted.get(Key::AssistantVoice).value, Value::Bool(false));
    assert_eq!(
        restarted.get(Key::AssistantProvider).value,
        Value::Text("codex".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantTtsPitch).value,
        Value::Integer(-12)
    );
    assert!(
        fs::read_to_string(files.user())
            .unwrap()
            .contains("[assistant]\nvoice = false")
    );
    let rejected = [
        (Key::AssistantProvider, Value::Text("aider".into())),
        (Key::AssistantProvider, Value::Text("Claude".into())),
        (Key::AssistantTtsEngine, Value::Text("say".into())),
        (Key::AssistantTtsVoice, Value::Text("en us; rm".into())),
        (Key::AssistantTtsVoice, Value::Text(String::new())),
        (Key::AssistantVadModel, Value::Text("relative/path".into())),
        (Key::AssistantTurnModel, Value::Text("~/turn.onnx".into())),
        (Key::AssistantTtsSpeed, Value::Integer(10)),
        (
            Key::AssistantEffort(Cli::Codex),
            Value::Text("extreme".into()),
        ),
        (
            Key::AssistantModel(Cli::Claude),
            Value::Text("opus; rm -rf".into()),
        ),
        (Key::AssistantPersonaFile, Value::Text("persona.md".into())),
        (Key::AssistantMemory, Value::Text("off".into())),
        (
            Key::AssistantTtsVoicepack,
            Value::Text("../../etc/passwd".into()),
        ),
        (
            Key::AssistantTtsVoicepack,
            Value::Text("relative/pack.bin".into()),
        ),
        (Key::AssistantVoiceWake, Value::Text("always".into())),
        (Key::AssistantOrca, Value::Text("yes".into())),
        (Key::AssistantOrca, Value::Integer(1)),
        (Key::AssistantTtsModel, Value::Text("kokoro".into())),
        (Key::AssistantTtsPitch, Value::Integer(13)),
        (Key::AssistantVoice, Value::Text("true".into())),
    ];
    for (key, bad) in rejected {
        let before = fs::read(files.user()).unwrap();
        assert!(owner.set(key, bad).is_err(), "{key:?}");
        assert_eq!(fs::read(files.user()).unwrap(), before);
    }
    fs::write(files.managed(), "[assistant]\nvoice = true\n").unwrap();
    let owner = files.owner();
    assert_eq!(owner.get(Key::AssistantVoice).value, Value::Bool(true));
    assert_eq!(owner.get(Key::AssistantVoice).origin, Origin::Nix);
}

#[test]
fn voice_defaults_on_once_both_required_models_are_set() {
    let files = Fixture::new();
    fs::write(
        files.managed(),
        "[assistant]\nvad_model = \"/m/vad.onnx\"\n",
    )
    .unwrap();
    assert_eq!(
        files.owner().get(Key::AssistantVoice).value,
        Value::Bool(false)
    );
    fs::write(
        files.managed(),
        "[assistant]\nvad_model = \"/m/vad.onnx\"\nasr_model = \"/m/asr\"\n",
    )
    .unwrap();
    let owner = files.owner();
    assert_eq!(owner.get(Key::AssistantVoice).value, Value::Bool(true));
    assert_eq!(owner.get(Key::AssistantVoice).origin, Origin::Default);
    fs::write(files.user(), "[assistant]\nvoice = false\n").unwrap();
    assert_eq!(
        files.owner().get(Key::AssistantVoice).value,
        Value::Bool(false)
    );
}

#[test]
fn assistant_speech_defaults_to_kokoro_with_the_tide_pack() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(
        owner.get(Key::AssistantTtsVoicepack).value,
        Value::Text("tide".into())
    );
    assert_eq!(
        owner.get(Key::AssistantTtsLoadOnConversation).value,
        Value::Bool(false)
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceWake).value,
        Value::Text("asr".into())
    );
    owner
        .set(Key::AssistantTtsVoicepack, Value::Text("af_heart".into()))
        .unwrap();
    owner
        .set(Key::AssistantVoiceWake, Value::Text("kws".into()))
        .unwrap();
    let restarted = files.owner();
    assert_eq!(
        restarted.get(Key::AssistantTtsVoicepack).value,
        Value::Text("af_heart".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantVoiceWake).value,
        Value::Text("kws".into())
    );
}

#[test]
fn assistant_models_nest_under_each_provider() {
    let files = Fixture::new();
    fs::write(
        files.managed(),
        "[assistant.models.gemini]\nmodel = \"gemini-4-neon\"\neffort = \"high\"\n",
    )
    .unwrap();
    let mut owner = files.owner();
    assert_eq!(owner.get(Key::AssistantPersona).value, Value::Bool(true));
    assert_eq!(owner.get(Key::AssistantMemory).value, Value::Bool(true));
    assert_eq!(
        owner.get(Key::AssistantModel(Cli::Claude)).value,
        Value::Text(String::new())
    );
    assert_eq!(
        owner.get(Key::AssistantModel(Cli::Gemini)).value,
        Value::Text("gemini-4-neon".into())
    );
    assert_eq!(
        owner.get(Key::AssistantEffort(Cli::Gemini)).origin,
        Origin::Nix
    );
    owner
        .set(
            Key::AssistantModel(Cli::Codex),
            Value::Text("gpt-6.2-sol".into()),
        )
        .unwrap();
    owner
        .set(
            Key::AssistantEffort(Cli::Codex),
            Value::Text("xhigh".into()),
        )
        .unwrap();
    owner.set(Key::AssistantMemory, Value::Bool(false)).unwrap();
    let written = fs::read_to_string(files.user()).unwrap();
    assert!(written.contains("[assistant.models.codex]"), "{written}");
    let restarted = files.owner();
    assert_eq!(
        restarted.get(Key::AssistantModel(Cli::Codex)).value,
        Value::Text("gpt-6.2-sol".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantEffort(Cli::Codex)).value,
        Value::Text("xhigh".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantMemory).value,
        Value::Bool(false)
    );
    assert_eq!(
        Key::parse("assistant.models.opencode.effort").unwrap(),
        Key::AssistantEffort(Cli::Opencode)
    );
    assert_eq!(Key::parse("assistant.orca").unwrap(), Key::AssistantOrca);
    assert_eq!(
        restarted.get(Key::AssistantOrca).value,
        Value::Text("auto".into())
    );
    owner
        .set(Key::AssistantOrca, Value::Text("false".into()))
        .unwrap();
    let restarted = files.owner();
    assert_eq!(
        restarted.get(Key::AssistantOrca).value,
        Value::Text("false".into())
    );
    fs::write(files.managed(), "[assistant]\norca = true\n").unwrap();
    let bool_managed = files.owner();
    assert_eq!(
        bool_managed.get(Key::AssistantOrca).value,
        Value::Text("true".into())
    );
    assert_eq!(bool_managed.get(Key::AssistantOrca).origin, Origin::Nix);
}

#[test]
fn voice_and_semantic_models_validate_and_persist_independently() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    for group in ["voice_models", "semantic_models"] {
        for cli in ["codex", "claude", "gemini", "agy", "opencode"] {
            let model = Key::parse(&format!("assistant.{group}.{cli}.model")).unwrap();
            let effort = Key::parse(&format!("assistant.{group}.{cli}.effort")).unwrap();
            owner
                .set(model, Value::Text("chosen-model".into()))
                .unwrap();
            owner.set(effort, Value::Text("low".into())).unwrap();
            assert!(owner.set(model, Value::Text("bad model\n".into())).is_err());
            assert!(owner.set(effort, Value::Text("bogus".into())).is_err());
            assert_eq!(
                files.owner().get(model).value,
                Value::Text("chosen-model".into())
            );
        }
    }
    assert_eq!(
        files.owner().get(Key::AssistantModel(Cli::Codex)).value,
        Value::Text(String::new())
    );
}

#[test]
fn contextual_entrances_validate_replay_controls_and_preserve_managed_values() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let enabled = Key::parse("assistant.contextual_entrances").unwrap();
    assert_eq!(files.owner().get(enabled).value, Value::Bool(true));
    files.owner().set(enabled, Value::Bool(false)).unwrap();
    assert_eq!(files.owner().get(enabled).value, Value::Bool(false));
    fs::write(
        files.managed(),
        "[assistant]\ncontextual_entrances = false\n",
    )
    .unwrap();
    let mut owner = files.owner();
    let seed = Key::parse("assistant.entrance_seed").unwrap();
    let variant = Key::parse("assistant.entrance_variant").unwrap();
    assert_eq!(owner.get(enabled).origin, Origin::Nix);
    owner.set(enabled, Value::Bool(true)).unwrap();
    owner.set(seed, Value::Integer(12345)).unwrap();
    owner.set(variant, Value::Text("wrap".into())).unwrap();
    assert!(owner.set(seed, Value::Integer(-1)).is_err());
    assert!(owner.set(variant, Value::Text("unknown".into())).is_err());
    owner.reload().unwrap();
    assert_eq!(owner.get(enabled).origin, Origin::Runtime);
    assert_eq!(files.owner().get(enabled).value, Value::Bool(false));
    assert_eq!(files.owner().get(seed).value, Value::Integer(12345));
    assert_eq!(files.owner().get(variant).value, Value::Text("wrap".into()));
}

#[test]
fn dragon_reduced_motion_persists_and_rejects_non_boolean_values() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    let key = Key::parse("assistant.reduced_motion").unwrap();
    assert_eq!(owner.get(key).value, Value::Bool(false));
    owner.set(key, Value::Bool(true)).unwrap();
    assert_eq!(files.owner().get(key).value, Value::Bool(true));
    assert!(owner.set(key, Value::Text("true".into())).is_err());
    assert_eq!(files.owner().get(key).value, Value::Bool(true));
}

#[test]
fn waiting_chatter_defaults_off_and_seed_is_bounded() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let chatter = Key::parse("assistant.waiting_chatter").unwrap();
    let seed = Key::parse("assistant.waiting_seed").unwrap();
    let mut owner = files.owner();
    assert_eq!(owner.get(chatter).value, Value::Bool(false));
    assert_eq!(owner.get(seed).value, Value::Integer(1));
    owner.set(chatter, Value::Bool(true)).unwrap();
    owner.set(seed, Value::Integer(12345)).unwrap();
    assert!(owner.set(seed, Value::Integer(-1)).is_err());
    assert!(owner.set(seed, Value::Integer(2147483647)).is_err());
    assert!(owner.set(chatter, Value::Text("true".into())).is_err());
    assert_eq!(files.owner().get(chatter).value, Value::Bool(true));
    assert_eq!(files.owner().get(seed).value, Value::Integer(12345));
}

#[test]
fn sheet_b_turn_defaults_off_and_takes_only_a_boolean() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let key = Key::parse("assistant.sheet_b_turn").unwrap();
    let mut owner = files.owner();
    assert_eq!(owner.get(key).value, Value::Bool(false));
    assert!(owner.set(key, Value::Text("true".into())).is_err());
    owner.set(key, Value::Bool(true)).unwrap();
    assert_eq!(files.owner().get(key).value, Value::Bool(true));
}

#[test]
fn managed_dragon_motion_override_survives_reload_without_writing_user_config() {
    let files = Fixture::new();
    fs::write(files.managed(), "[assistant]\nreduced_motion = true\n").unwrap();
    let mut owner = files.owner();
    let key = Key::AssistantReducedMotion;
    assert_eq!(owner.get(key).value, Value::Bool(true));
    assert_eq!(owner.get(key).origin, Origin::Nix);
    owner.set(key, Value::Bool(false)).unwrap();
    owner.reload().unwrap();
    assert_eq!(owner.get(key).value, Value::Bool(false));
    assert_eq!(owner.get(key).origin, Origin::Runtime);
    assert!(!files.user().exists());
    assert_eq!(files.owner().get(key).value, Value::Bool(true));
}

#[test]
fn assistant_backend_defaults_to_local_and_validates_opt_in_orca_settings() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(
        owner.get(Key::AssistantBackend).value,
        Value::Text("local".into())
    );
    assert_eq!(
        owner.get(Key::AssistantOrcaBot).value,
        Value::Text("Tohru".into())
    );
    assert_eq!(
        owner.get(Key::AssistantOrcaVoiceChat).value,
        Value::Text("home".into())
    );
    assert_eq!(
        owner.get(Key::AssistantOrcaOffline).value,
        Value::Text("error".into())
    );
    owner
        .set(Key::AssistantBackend, Value::Text("orca".into()))
        .unwrap();
    owner
        .set(Key::AssistantOrcaBot, Value::Text("Tohru Prime".into()))
        .unwrap();
    owner
        .set(Key::AssistantOrcaVoiceChat, Value::Text("new".into()))
        .unwrap();
    owner
        .set(Key::AssistantOrcaOffline, Value::Text("local".into()))
        .unwrap();
    let restarted = files.owner();
    assert_eq!(
        restarted.get(Key::AssistantBackend).value,
        Value::Text("orca".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantOrcaBot).value,
        Value::Text("Tohru Prime".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantOrcaVoiceChat).value,
        Value::Text("new".into())
    );
    owner
        .set(
            Key::AssistantOrcaVoiceChat,
            Value::Text("foreground".into()),
        )
        .unwrap();
    assert_eq!(
        files.owner().get(Key::AssistantOrcaVoiceChat).value,
        Value::Text("foreground".into())
    );
    owner
        .set(Key::AssistantOrcaVoiceChat, Value::Text("quick".into()))
        .unwrap();
    assert_eq!(
        files.owner().get(Key::AssistantOrcaVoiceChat).value,
        Value::Text("quick".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantOrcaOffline).value,
        Value::Text("local".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantQuickVoiceModel).value,
        Value::Text("claude-sonnet-5-5".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantQuickVoiceEffort).value,
        Value::Text("low".into())
    );
    assert_eq!(
        restarted.get(Key::AssistantQuickVoiceCache).value,
        Value::Bool(false)
    );
    owner
        .set(
            Key::AssistantQuickVoiceModel,
            Value::Text("claude-opus-5-5".into()),
        )
        .unwrap();
    owner
        .set(Key::AssistantQuickVoiceEffort, Value::Text("medium".into()))
        .unwrap();
    owner
        .set(Key::AssistantQuickVoiceCache, Value::Bool(true))
        .unwrap();
    let quick = files.owner();
    assert_eq!(
        quick.get(Key::AssistantQuickVoiceModel).value,
        Value::Text("claude-opus-5-5".into())
    );
    assert_eq!(
        quick.get(Key::AssistantQuickVoiceEffort).value,
        Value::Text("medium".into())
    );
    assert_eq!(
        quick.get(Key::AssistantQuickVoiceCache).value,
        Value::Bool(true)
    );
    for (key, bad) in [
        (Key::AssistantBackend, Value::Text("auto".into())),
        (Key::AssistantBackend, Value::Text("Orca".into())),
        (Key::AssistantOrcaBot, Value::Text(String::new())),
        (Key::AssistantOrcaBot, Value::Text("   ".into())),
        (Key::AssistantOrcaBot, Value::Text("../etc".into())),
        (Key::AssistantOrcaBot, Value::Text("Tohru;rm".into())),
        (Key::AssistantOrcaVoiceChat, Value::Text("thread".into())),
        (Key::AssistantOrcaOffline, Value::Text("fallback".into())),
        (Key::AssistantOrcaTransport, Value::Text("auto".into())),
        (Key::AssistantQuickVoiceModel, Value::Text("gpt-6".into())),
        (Key::AssistantQuickVoiceModel, Value::Text(String::new())),
        (
            Key::AssistantQuickVoiceModel,
            Value::Text("claude-x y".into()),
        ),
        (Key::AssistantQuickVoiceEffort, Value::Text(String::new())),
        (Key::AssistantQuickVoiceEffort, Value::Text("loud".into())),
        (Key::AssistantQuickVoiceCache, Value::Text("yes".into())),
    ] {
        let before = fs::read(files.user()).unwrap();
        assert!(owner.set(key, bad).is_err(), "{key:?}");
        assert_eq!(fs::read(files.user()).unwrap(), before);
    }
    fs::write(
        files.managed(),
        "[assistant]\nbackend = \"orca\"\norca_bot = \"Tohru\"\n",
    )
    .unwrap();
    let managed = files.owner();
    assert_eq!(
        managed.get(Key::AssistantBackend).value,
        Value::Text("orca".into())
    );
    assert_eq!(managed.get(Key::AssistantBackend).origin, Origin::Nix);
}

#[test]
fn voice_source_is_persisted_and_rejects_control_characters() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(
        Key::parse("assistant.voice_source").unwrap(),
        Key::AssistantVoiceSource
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceSource).value,
        Value::Text(String::new())
    );
    assert!(
        owner
            .set(Key::AssistantVoiceSource, Value::Text("bad\nsource".into()))
            .is_err()
    );
    owner
        .set(
            Key::AssistantVoiceSource,
            Value::Text("alsa_input.usb-mic".into()),
        )
        .unwrap();
    assert_eq!(
        files.owner().get(Key::AssistantVoiceSource).value,
        Value::Text("alsa_input.usb-mic".into())
    );
}

#[test]
fn integrated_assistant_keys_remain_distinct_and_enumerated() {
    let names: std::collections::BTreeSet<_> = Key::ALL.iter().map(|key| key.name()).collect();
    assert_eq!(names.len(), Key::ALL.len());
    for key in [
        Key::AssistantVoiceSource,
        Key::AssistantReducedMotion,
        Key::AssistantContextualEntrances,
        Key::AssistantEntranceSeed,
        Key::AssistantEntranceVariant,
        Key::AssistantSheetBTurn,
        Key::AssistantBackend,
        Key::AssistantOrcaBot,
        Key::AssistantOrcaVoiceChat,
        Key::AssistantOrcaOffline,
        Key::AssistantQuickVoiceModel,
        Key::AssistantQuickVoiceEffort,
        Key::AssistantQuickVoiceCache,
        Key::AssistantOrca,
        Key::AssistantDiscordEnabled,
        Key::AssistantDiscordDestination,
        Key::AssistantDiscordReceive,
        Key::AssistantDiscordRead,
        Key::AssistantDiscordPost,
        Key::AssistantDiscordDesktopFirst,
        Key::AssistantDiscordTokenFile,
        Key::AssistantDiscordGuildId,
        Key::AssistantDiscordAllowedUserId,
        Key::AssistantDiscordChannels,
    ] {
        assert!(Key::ALL.contains(&key));
        assert_eq!(Key::parse(key.name()).unwrap(), key);
    }
}

#[test]
fn discord_defaults_validation_persistence_and_managed_controls() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(
        owner.get(Key::AssistantDiscordDestination).value,
        Value::Text("channel".into())
    );
    assert_eq!(
        owner.get(Key::AssistantDiscordAllowedUserId).value,
        Value::Text(String::new())
    );
    for key in [
        Key::AssistantDiscordReceive,
        Key::AssistantDiscordEnabled,
        Key::AssistantDiscordRead,
        Key::AssistantDiscordPost,
        Key::AssistantDiscordDesktopFirst,
    ] {
        assert_eq!(owner.get(key).value, Value::Bool(false));
        owner.set(key, Value::Bool(true)).unwrap();
    }
    for (key, valid, invalid) in [
        (Key::AssistantDiscordDestination, "dm", "group-dm"),
        (Key::AssistantDiscordGuildId, "123456789", "../guild"),
        (Key::AssistantDiscordAllowedUserId, "123456789", "@user"),
        (Key::AssistantDiscordChannels, "123, 456", "123,,456"),
        (
            Key::AssistantDiscordTokenFile,
            "/home/me/.config/tohru/discord-token",
            "raw-token",
        ),
    ] {
        assert_eq!(Key::parse(key.name()).unwrap(), key);
        assert!(owner.set(key, Value::Text(invalid.into())).is_err());
        owner.set(key, Value::Text(valid.into())).unwrap();
        assert_eq!(files.owner().get(key).value, Value::Text(valid.into()));
    }
    for invalid in [
        " ",
        "0",
        "09",
        "-1",
        "9 ",
        "９",
        "18446744073709551616",
        "111111111111111111111",
    ] {
        assert!(
            owner
                .set(
                    Key::AssistantDiscordAllowedUserId,
                    Value::Text(invalid.into())
                )
                .is_err()
        );
    }
    for valid in ["18446744073709551615", "9", ""] {
        owner
            .set(
                Key::AssistantDiscordAllowedUserId,
                Value::Text(valid.into()),
            )
            .unwrap();
        assert_eq!(
            files.owner().get(Key::AssistantDiscordAllowedUserId).value,
            Value::Text(valid.into())
        );
    }
    assert!(
        owner
            .set(
                Key::AssistantDiscordChannels,
                Value::Text(vec!["123"; 33].join(","))
            )
            .is_err()
    );
    fs::write(files.managed(), "[assistant.discord]\npost = false\n").unwrap();
    let mut managed = files.owner();
    assert_eq!(
        managed.get(Key::AssistantDiscordPost).value,
        Value::Bool(false)
    );
    managed
        .set(Key::AssistantDiscordPost, Value::Bool(true))
        .unwrap();
    assert!(managed.get(Key::AssistantDiscordPost).runtime_override);
    assert_eq!(
        files.owner().get(Key::AssistantDiscordPost).value,
        Value::Bool(false)
    );
}

#[test]
fn discord_desktop_timeout_is_bounded_persisted_and_managed() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    let key = Key::AssistantDiscordDesktopTimeoutSeconds;
    assert_eq!(owner.get(key).value, Value::Integer(60));
    for invalid in [0, 9, 301] {
        assert!(owner.set(key, Value::Integer(invalid)).is_err());
    }
    owner.set(key, Value::Integer(30)).unwrap();
    assert_eq!(files.owner().get(key).value, Value::Integer(30));
    fs::write(
        files.managed(),
        "[assistant.discord]\ndesktop_first = true\ndesktop_timeout_seconds = 90\n",
    )
    .unwrap();
    let managed = files.owner();
    assert_eq!(managed.get(key).value, Value::Integer(90));
    assert_eq!(
        managed.get(Key::AssistantDiscordDesktopFirst).value,
        Value::Bool(true)
    );
}

#[test]
fn discord_author_id_invalid_disk_and_managed_settings_are_rejected() {
    let files = Fixture::new();
    for invalid in [
        "' '",
        "'09'",
        "'@user'",
        "'18446744073709551616'",
        "9",
        "true",
    ] {
        fs::write(
            files.user(),
            format!("[assistant.discord]\nallowed_user_id = {invalid}\n"),
        )
        .unwrap();
        assert!(Owner::load(files.user(), None).is_err());
    }
    fs::write(files.user(), "[assistant.discord]\nallowed_user_id = '9'\n").unwrap();
    fs::write(
        files.managed(),
        "[assistant.discord]\nallowed_user_id = ''\n",
    )
    .unwrap();
    let mut owner = files.owner();
    assert_eq!(
        owner.get(Key::AssistantDiscordAllowedUserId).value,
        Value::Text(String::new())
    );
    owner
        .set(Key::AssistantDiscordAllowedUserId, Value::Text("8".into()))
        .unwrap();
    assert!(
        owner
            .get(Key::AssistantDiscordAllowedUserId)
            .runtime_override
    );
    assert_eq!(
        files.owner().get(Key::AssistantDiscordAllowedUserId).value,
        Value::Text(String::new())
    );
    fs::write(
        files.managed(),
        "[assistant.discord]\nallowed_user_id = 'malformed'\n",
    )
    .unwrap();
    assert!(Owner::load(files.user(), Some(files.managed())).is_err());
}

#[test]
fn portability_settings_use_native_validation_and_managed_ownership() {
    let fixture = Fixture::new();
    fs::write(fixture.managed(), "").unwrap();
    let mut owner = fixture.owner();
    assert_eq!(
        owner.get(Key::FontText).value,
        Value::Text("Noto Sans".into())
    );
    assert_eq!(
        owner.get(Key::ShortcutsMode).value,
        Value::Text("compositor".into())
    );
    assert!(
        owner
            .set(Key::ShortcutsMode, Value::Text("capture-all".into()))
            .is_err()
    );
    owner
        .set(Key::ShortcutLauncher, Value::Text("<Super>space".into()))
        .unwrap();
    assert_eq!(owner.get(Key::WallpaperEnabled).value, Value::Bool(false));
    assert_eq!(
        owner.get(Key::IdleOwner).value,
        Value::Text("external".into())
    );
    owner.set(Key::WallpaperEnabled, Value::Bool(true)).unwrap();
    owner
        .set(Key::IdleLockSeconds, Value::Integer(600))
        .unwrap();
    assert!(owner.set(Key::IdleLockSeconds, Value::Integer(-1)).is_err());
    assert!(
        owner
            .set(Key::IdleOwner, Value::Text("invented".into()))
            .is_err()
    );
    assert!(owner.set(Key::FontText, Value::Text("\n".into())).is_err());
    assert!(
        owner
            .set(Key::VoiceEnvironment, Value::Text("relative.toml".into()))
            .is_err()
    );
    fs::write(
        fixture.managed(),
        "[appearance]\nfont_text = 'Managed Sans'\n[wallpaper]\nenabled = false\n",
    )
    .unwrap();
    owner.reload().unwrap();
    assert!(owner.get(Key::FontText).managed);
    assert_eq!(owner.get(Key::WallpaperEnabled).value, Value::Bool(false));
    assert!(
        fs::read_to_string(fixture.user())
            .unwrap()
            .contains("enabled = true")
    );
}

#[test]
fn voice_profiles_defaults_validation_and_nested_tables() {
    let files = Fixture::new();
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert_eq!(
        owner.get(Key::AssistantVoiceHighEnabled).value,
        Value::Bool(false)
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceProfileThreshold).value,
        Value::Integer(50)
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceLowDevice).value,
        Value::Text("cpu".into())
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceLowPrecision).value,
        Value::Text("int8".into())
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceHighDevice).value,
        Value::Text("cuda".into())
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceHighPrecision).value,
        Value::Text("bfloat16".into())
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceHighTtsModel).value,
        Value::Text("voice-tts".into())
    );
    assert_eq!(
        owner.get(Key::AssistantVoiceHighAsrModel).value,
        Value::Text(String::new())
    );
    assert_eq!(
        Key::parse("assistant.voice_profiles.high.tts_model").unwrap(),
        Key::AssistantVoiceHighTtsModel
    );
    for (key, invalid) in [
        (Key::AssistantVoiceProfileThreshold, Value::Integer(0)),
        (Key::AssistantVoiceProfileThreshold, Value::Integer(101)),
        (Key::AssistantVoiceHighVramMib, Value::Integer(-1)),
        (Key::AssistantVoiceLowDevice, Value::Text("cuda".into())),
        (
            Key::AssistantVoiceLowPrecision,
            Value::Text("bfloat16".into()),
        ),
        (Key::AssistantVoiceHighDevice, Value::Text("cpu".into())),
        (Key::AssistantVoiceHighPrecision, Value::Text("int4".into())),
        (Key::AssistantVoiceHighTtsModel, Value::Text(String::new())),
        (
            Key::AssistantVoiceHighTtsModel,
            Value::Text("/mnt/models/voice-tts".into()),
        ),
        (
            Key::AssistantVoiceHighTtsModel,
            Value::Text("Voice-TTS".into()),
        ),
        (
            Key::AssistantVoiceHighAsrModel,
            Value::Text("../voice-asr".into()),
        ),
        (
            Key::AssistantVoiceHighTtsSpeaker,
            Value::Text("Serena Smith".into()),
        ),
        (Key::AssistantVoiceHighPython, Value::Text("python3".into())),
        (Key::AssistantVoiceHighEnabled, Value::Text("true".into())),
    ] {
        assert!(
            owner.set(key, invalid.clone()).is_err(),
            "{key:?} accepted {invalid:?}"
        );
    }
    owner
        .set(Key::AssistantVoiceHighEnabled, Value::Bool(true))
        .unwrap();
    owner
        .set(Key::AssistantVoiceProfileThreshold, Value::Integer(35))
        .unwrap();
    owner
        .set(
            Key::AssistantVoiceHighAsrModel,
            Value::Text("whisper-large-v3-turbo".into()),
        )
        .unwrap();
    owner
        .set(
            Key::AssistantVoiceHighPython,
            Value::Text("/opt/voice-gpu/bin/python3".into()),
        )
        .unwrap();
    let written = fs::read_to_string(files.user()).unwrap();
    assert!(
        written.contains("[assistant.voice_profiles]")
            && written.contains("vram_threshold_percent = 35")
    );
    assert!(
        written.contains("[assistant.voice_profiles.high]") && written.contains("enabled = true")
    );
    let restarted = Owner::load(files.user(), None).unwrap();
    assert_eq!(
        restarted.get(Key::AssistantVoiceProfileThreshold).value,
        Value::Integer(35)
    );
    assert_eq!(
        restarted.get(Key::AssistantVoiceHighAsrModel).value,
        Value::Text("whisper-large-v3-turbo".into())
    );
    fs::write(
        files.user(),
        "[assistant.voice_profiles.high]\nprecision = 'int4'\n",
    )
    .unwrap();
    assert!(Owner::load(files.user(), None).is_err());
}

#[test]
fn needs_you_interval_defaults_to_five_minutes_and_zero_turns_it_off() {
    let files = Fixture::new();
    let key = Key::parse("assistant.orca_needs_you_minutes").unwrap();
    assert_eq!(key.name(), "assistant.orca_needs_you_minutes");
    let mut owner = Owner::load(files.user(), None).unwrap();
    assert_eq!(owner.get(key).value, Value::Integer(5));
    for invalid in [
        Value::Integer(-1),
        Value::Integer(1441),
        Value::Bool(false),
        Value::Text("5".into()),
    ] {
        assert!(owner.set(key, invalid).is_err());
    }
    owner.set(key, Value::Integer(0)).unwrap();
    assert_eq!(
        Owner::load(files.user(), None).unwrap().get(key).value,
        Value::Integer(0)
    );
    assert!(
        fs::read_to_string(files.user())
            .unwrap()
            .contains("[assistant]\norca_needs_you_minutes = 0")
    );
    fs::write(files.user(), "[assistant]\norca_needs_you_minutes = 1440\n").unwrap();
    owner.reload().unwrap();
    assert_eq!(owner.get(key).value, Value::Integer(1440));
}

#[test]
fn assistant_host_stays_in_the_bar_unless_it_reads_app() {
    let files = Fixture::new();
    fs::write(files.managed(), "").unwrap();
    let mut owner = files.owner();
    assert_eq!(
        owner.get(Key::AssistantHost).value,
        Value::Text("bar".into())
    );
    assert!(
        owner
            .set(Key::AssistantHost, Value::Text("both".into()))
            .is_err()
    );
    owner
        .set(Key::AssistantHost, Value::Text("app".into()))
        .unwrap();
    assert_eq!(
        files.owner().get(Key::AssistantHost).value,
        Value::Text("app".into())
    );
    for unreadable in ["\"App\"", "\"\"", "true", "3", "[\"app\"]"] {
        fs::write(
            files.managed(),
            format!("[assistant]\nhost = {unreadable}\n"),
        )
        .unwrap();
        let owner = files.owner();
        assert_eq!(
            owner.get(Key::AssistantHost).value,
            Value::Text("bar".into()),
            "{unreadable}"
        );
        assert_eq!(owner.warnings().len(), 1, "{unreadable}");
    }
}
