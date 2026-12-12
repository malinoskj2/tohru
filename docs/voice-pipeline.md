# Voice streaming and measurement

Voice runs inside the bar's existing service, not a separate systemd unit. `voice.luau`
starts `tohru-voice` only when enabled. Pleamar's opt-in `{stderr="inherit"}` passes
its diagnostics to the bar's stderr; stdout remains newline-delimited JSON. With
Home Manager's systemd services, stderr reaches `tohru-bar.service`'s journal by
systemd's normal stream inheritance. Foreground execution prints the same events
on stderr. No transcript, response, audio or provider credentials are logged.

```sh
journalctl --user -u tohru-bar.service -f -o cat
journalctl --user -u tohru-bar.service --since '10 minutes ago' -o cat | rg 'tohru-voice:'
TOHRU_VOICE_LOG=off tohru-voice ...  # disable metadata diagnostics
```

Each spoken sentence's `synthesis_ready` names the `profile` (`high` or `low`) and
the `engine` that actually made it, such as `qwen3-tts voice-tomoko (kuroki_tomoko)`
or `kokoro`. `speech_profile` is logged when an answer's first clip is ready and
again whenever a later sentence comes from a different engine, so a sentence the
high worker could not speak shows up as a switch to `low`, next to a
`voice profile:` line giving the reason.

To keep the audio itself while investigating how a voice sounds, set
`TOHRU_VOICE_CLIP_DIR` to an existing directory in the service environment. Each
synthesized sentence is then written there, untrimmed, as a 32-bit float WAV at
the engine's own rate, named for its answer, its place in that answer and its
profile and engine, for example `g46-03-high-qwen3-tts-voice-tomoko-kuroki-tomoko.wav`.
Nothing is kept when the variable is unset.

The default metadata volume is per utterance, sentence and lifecycle transition,
not per audio frame or provider token. Errors carry stage and exception class;
the detailed human error goes through the private UI protocol. A `session` ID
separates process restarts; monotonic nanoseconds order stages within a boot.
`turn_id` links VAD/ASR finalization and the committed shell turn; `generation`
links the speech stream, synthesis and playback. `speech_stream_start` records the
command-reader timestamp after the assistant's start event, not provider compute
start or SQLite commit duration. `first_provider_text` records arrival at the voice
command reader. Speculative text gets neither event until its whole draft passes
tool-marker validation and a successful database commit.

`asr_finalize_start.last_speech_ns` is the last VAD-positive **application window**,
not physical microphone speech end. `asr_finalize_end`, `turn`,
`speech_stream_start`, `first_provider_text`, `synthesis_start`, `synthesis_ready`
and `sentence_first_write` locate endpointing, ASR finalization, provider delivery,
synthesis and playback submission separately. ASR streaming work overlaps capture;
finalization timing alone is not total ASR CPU time. Input buffering/device latency
and provider transport are included in their surrounding application stages.

`sentence_first_write` means a pacat pipe write/flush completed. The requested
60 ms Pulse buffer is a configuration request, not a measurement of actual device
latency. `inter_sentence_application_gap` excludes waveform padding and device
buffering. `interruption_detected` marks the application's threshold decision;
`audio_cancel_requested` and `player_stop_requested` mark cancellation/kill requests,
not acoustic silence. `spoken_so_far` reports completed application-paced segments
and marks remaining playback uncertain; it no longer estimates partial words.
None of these events measures a loudspeaker or physical room echo.

## Optional semantic floor decisions

`TOHRU_VOICE_SEMANTIC=on` opts the voice process into experimental semantic gating;
the default is off. No Nix change, service or model download is required. Claude
and Codex reuse the existing silent, tool-free speculative call with prior context.
Only an explicitly requested semantic draft parses the strict first-line protocol:
`WAIT` alone (or newline-terminated), or `RESPOND` followed by a newline and an answer. Ordinary prose and
labels inside user text have no protocol authority. Answers remain behind the
existing tool-marker validation, commit, cancellation and rollback gates. A complete
first line emits intent immediately; RESPOND schedules handoff, never speech or
commit. Answer text is withheld until whole-output validation; WAIT stops the
tool-free provider early when delimited, or is accepted at EOF. Semantic provider
work has a 30-second deadline; a stopped promoted draft falls back once to the
ordinary answer path rather than persisting an unvalidated fragment.

WAIT retains the floor. New speech invalidates the token and ASR changes invalidate
the text match. Final recognition is checked again; a changed final cancels the old
draft and uses the ordinary path once. Confirmed WAIT on unchanged final text, or
a narrow explicit hold (`hold on`, `let me think`, `let me work this out`, `give me
a moment`, `wait a moment` at the end), retains at most 4096 characters for the next
utterance. After six quiet seconds capture ends, but a confirmed WAIT never becomes
RESPOND because of a timer. The 30-second capture ceiling and two-draft budget remain.

Unsupported backends (including Orca), malformed protocol, errors and timeouts
fall back once to ordinary acoustic endpointing, with a metadata reason. Unsupported
backends also display an explicit capability warning once per conversation context.
Absent decisions get six quiet seconds before fallback; errors and exhausted budgets
use the ordinary acoustic hold without another classification retry. This can take
the floor prematurely on unclassified thinking aloud, but avoids silently losing
requests. Narrow trailing handoffs (`go ahead`, `your turn`, `over to you`, `what do
you think`) provide an escape to the normal provider path, also checked after final
ASR. This heuristic can misread quoted language; semantic mode is not enabled by
default. Backend changes/end discard capture authority. Metadata-only
`semantic_decision`, `semantic_deferred` and `semantic_fallback` events expose decisions and fallback;
existing draft/stream events expose call and playback costs without transcript logs.

Local SQLite retains schema version 1, adds an optional default-empty delivery
column, preserves full assistant text and attaches a separate
`delivery` note to the interrupted answer when the next turn is committed. Fresh
provider transcript reconstruction includes that note; resumed native sessions
receive it on the next request. Native sessions still contain the full generated
answer: their history is not rewritten or claimed to reflect physical hearing.
Orca receives the same note in its request, but its remote history has no separately
reconciled delivery field. Metadata is unavailable if no subsequent request is sent.
Pauses/backchannels retain the playback generation and resume it; only confirmed
interruption supplies the note. New queued replies clear evidence from old replies.
Older schema-1 helpers ignore this additive field and can still read/write the
database; their exports may omit delivery metadata and their prompts ignore it.
No production database was opened or downgraded. The unshipped earlier candidate's
schema-2 test databases must be exported with that candidate and imported into a
fresh database to use this revision; do not change a production schema version by hand.

See [measurement and remaining gates](../internal/natural-turn-measurement.md).

## Pipeline and safety

Regular voice turns stream provider deltas through a separate controller listener.
Only completed sentences leave the text buffer before answer completion. Fenced code,
inline code and Markdown links are held until their delimiters balance; an unfinished
fence at completion becomes a chat cue. Final fragments flush once. Text is bounded
at 16 KiB per answer; exceeding that limit closes speech with a chat cue. This is a
resource ceiling, not a summary algorithm. Normal answers use the existing provider
voice instruction (one to three concise sentences, essential qualifications and tool
outcomes preserved); chat retains the provider's complete text. No summarization call
is added and the old 600-character truncation is removed.

Speculative calls remain silent, including a promoted draft while it can still
produce `<<needs-tools>>`. A completed draft's asynchronous commit remains cancellable;
failed commits are not spoken and cancelled successful commits are rolled back.
The ordinary tools-enabled provider path remains responsible for tool execution.

The optional Orca backend keeps its backend-aware arguments and sync path. It
does not start speculative local drafts or roll back Orca chats through SQLite.
Replies delivered as a whole final turn still speak once; start/end speech can
carry the final text when no deltas were observed. Proactive spoken alerts use
their own speech generation, respect DND/lock/conversation/busy gates, and remain
interruptible. Changing backend or bot identity invalidates old speech and drops
the old backend's conversation ID. Source selection is independent of backend;
`assistant.orca` CLI context and Home Manager `assistant.orcaBot` remain distinct.

One synthesis producer owns the engine protocol per answer. A semaphore admits
one next utterance, queued **or** in inference, beside the currently playing clip.
Sentence chunks are synthesized once, avoiding a second split inside the engine.
A final fragment can share the preceding sentence if already buffered when the
next synthesis starts. Speech cancellation invalidates text commands and callbacks,
stops the player, and prevents obsolete generated audio from reaching playback.
Inference already running finishes/discards its result before the next job uses the
engine. Kokoro waits/headers/clip sizes are bounded, protocol errors unload the worker,
and engine replacement/retirement serializes with inference. EOF and SIGTERM stop
capture/playback and unload the engine before exit.

Kokoro exports substantial near-silent padding. Playback trims only samples below
-80 dBFS outside the first/last sound and retains an 80 ms guard at both ends.
Viseme times shift with the retained samples. This removes synthetic padding while
preserving quiet consonants and a pause between phrases; it is not voice activity
recognition or a measured acoustic onset.

## Microphone and transcript

**Settings → System → Microphone** cycles PulseAudio and PipeWire source names.
An empty setting prefers an echo-cancel input when available and otherwise uses
the audio server's default input. If the default is unavailable or is a playback
monitor, Tohru warns and tries another input. Tohru opens a playback monitor only
if you select it explicitly. When a configured input disconnects, Tohru selects
an available input and returns to the configured one when it reconnects.
Set `assistant.voice_source` through `tohru config set` or set
`programs.tohru.assistant.voice.source` in Home Manager. `TOHRU_VOICE_SOURCE`
takes precedence.
Changing the source restarts capture/service and invalidates old process callbacks.
Settings' metadata refreshes when opened or a source changes. `tohru-voice --devices`
queries metadata without loading models or opening the microphone.

Native PulseAudio's `module-echo-cancel.c` driver or explicit `aec.method=webrtc`
properties identify the AEC module. Tohru reports **unknown** for other sources
and uses an adaptive echo threshold. Measuring cancellation and checking the
playback reference route require separate tests.

Playback blocks ordinary wake and recognition during speech and for 400 ms
after audio is sent to the player. Barge-in can still check for an interruption
above the echo threshold. An unconfirmed interruption ends after one second or
when capture disconnects. For eight seconds after playback, recognition can drop
a transcript of four or more words that matches the opening of the completed
speech. A matching streaming fragment waits for more words or the final
transcript before it can interrupt playback. Common interruption commands such
as “stop” still take effect immediately, and short requests remain eligible at
finalization.

The dragon shows at most 240 characters of a wake-accepted live transcript, never
unrelated pre-wake chatter. Final text lingers five seconds; conversation end,
voice disable and process failure clear it. The display does not alter wake,
follow-up, speculative draft, backchannel or conversation timeout rules.

## Reproduce

`cargo test --manifest-path voice/Cargo.toml` drives the service's state machine,
streaming speech parser, speaker and voice profiles with fake recognizers,
speakers and audio devices. For real models, follow
[native-voice.md](native-voice.md#verify-without-microphone-access): `--evaluate`
runs single operations, `--replay` runs a WAV through the real VAD, ASR and turn
state machine, and `tools/voice-native-contract.py` runs the packaged service
with fake `parec`, `pacat` and `pactl` inside a `gpu-run` reservation. First
inspect the shared `$MODEL_ROOT/{catalog.json,readiness.json,README.md}`; do not
download weights or create another model copy. The model command must remain
foreground within its reservation through unload.

For live end-to-end checks, run the same fixed prompts (short answer, long answer,
interruption, unfinished request resumed while thinking, tool action, follow-up)
with the same source/sink/models/provider, capture metadata logs, and repeat warm
and fresh-worker conditions. Check full chat outcomes and what was spoken, not just
timestamps. To measure physical output, record a calibrated electrical/acoustic
loopback using a separate recorder and align the captured signal to a known trigger.
Pulse monitor capture is only a virtual-server observation; pipe writes, requested
latency, waveform thresholds and source names cannot establish acoustic onset,
physical interruption latency, ASR accuracy or echo cancellation effectiveness.
