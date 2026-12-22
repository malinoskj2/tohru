use anyhow::{Context, Result, ensure};
use ort::{
    session::{RunOptions, Session},
    value::Tensor,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Cursor,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub engine: String,
    pub model: PathBuf,
    pub voicepack: String,
    pub voice: String,
    pub speed: i32,
    pub pitch: i32,
    pub load_on_conversation: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            engine: "kokoro".into(),
            model: PathBuf::new(),
            voicepack: "tide".into(),
            voice: "en-us+f3".into(),
            speed: 100,
            pitch: 3,
            load_on_conversation: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Clip {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub phonemes: String,
    pub timeline: Vec<(f64, f64, u8)>,
}

impl Clip {
    /// Milliseconds from the clip's first sample to its first one above -40 dBFS.
    #[must_use]
    pub fn onset_ms(&self) -> f64 {
        let first = self
            .samples
            .iter()
            .position(|s| s.abs() >= 0.01)
            .unwrap_or(0);
        (first as f64 * 1000. / f64::from(self.rate.max(1))).round()
    }

    pub fn trim_start(&mut self) {
        if let Some(first) = self.samples.iter().position(|s| s.abs() >= 0.0001) {
            let start = first.saturating_sub((self.rate as f64 * 0.08).round() as usize);
            let offset = start as f64 / self.rate as f64;
            self.timeline = self
                .timeline
                .iter()
                .filter(|(_, b, _)| *b > offset)
                .map(|(a, b, m)| ((a - offset).max(0.), b - offset, *m))
                .collect();
            self.samples.drain(..start);
        }
    }

    pub fn trim_end(&mut self) {
        let last = self.samples.iter().rposition(|s| s.abs() >= 0.0001);
        let end = last.map_or(0, |last| {
            (last + (self.rate as f64 * 0.08).round() as usize + 1).min(self.samples.len())
        });
        self.samples.truncate(end);
    }

    pub fn trim(&mut self) {
        let first = self.samples.iter().position(|s| s.abs() >= 0.0001);
        let last = self.samples.iter().rposition(|s| s.abs() >= 0.0001);
        if let (Some(first), Some(last)) = (first, last) {
            let guard = (self.rate as f64 * 0.08).round() as usize;
            let start = first.saturating_sub(guard);
            let end = (last + guard + 1).min(self.samples.len());
            let offset = start as f64 / self.rate as f64;
            let length = (end - start) as f64 / self.rate as f64;
            self.timeline = self
                .timeline
                .iter()
                .filter(|(a, b, _)| *b > offset && *a < end as f64 / self.rate as f64)
                .map(|(a, b, m)| ((a - offset).max(0.), (b - offset).min(length), *m))
                .collect();
            self.samples = self.samples[start..end].to_vec();
        }
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(path, spec)?;
        for sample in &self.samples {
            writer.write_sample(*sample)?;
        }
        writer.finalize()?;
        Ok(())
    }
}

pub struct Kokoro {
    session: Session,
    vocab: HashMap<char, i64>,
    pack: Vec<f32>,
    frontend: crate::frontend::English,
}

impl Kokoro {
    pub fn new(settings: &Settings, assets: &Path) -> Result<Self> {
        ensure!(
            !settings.model.as_os_str().is_empty(),
            "assistant.tts_model is not set (the Kokoro folder holding model.onnx, tokenizer.json and voices/)"
        );
        let model = ["model.onnx", "kokoro-v1.0.onnx", "model_fp32.onnx"]
            .into_iter()
            .map(|name| settings.model.join(name))
            .find(|p| p.is_file() && settings.model.join("tokenizer.json").is_file())
            .with_context(|| {
                format!(
                    "assistant.tts_model: {} has no model.onnx and tokenizer.json",
                    settings.model.display()
                )
            })?;
        let tokenizer: serde_json::Value =
            serde_json::from_slice(&std::fs::read(settings.model.join("tokenizer.json"))?)?;
        let vocab = tokenizer["model"]["vocab"]
            .as_object()
            .context("missing Kokoro vocabulary")?
            .iter()
            .filter_map(|(s, n)| {
                let mut chars = s.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Some((c, n.as_i64()?))
            })
            .collect();
        let pack_path = if settings.voicepack == "tide" {
            assets.join("tohru-tide.bin")
        } else if Path::new(&settings.voicepack).is_absolute() {
            PathBuf::from(&settings.voicepack)
        } else {
            ensure!(
                !settings.voicepack.contains("..")
                    && settings
                        .voicepack
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)),
                "invalid voicepack name"
            );
            settings
                .model
                .join("voices")
                .join(format!("{}.bin", settings.voicepack))
        };
        let bytes = std::fs::read(&pack_path)
            .with_context(|| format!("read voicepack {}", pack_path.display()))?;
        ensure!(
            bytes.len() % 1024 == 0 && bytes.len() >= 2048,
            "voicepack needs rows of 256 float32 values"
        );
        let pack = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect();
        // Match Python Kokoro's thread and default spinning policy. The
        // VAD and turn sessions separately disable worker spinning.
        let builder = || crate::acoustic::builder(4);
        let mut bytes = std::fs::read(&model)
            .with_context(|| format!("read Kokoro model {}", model.display()))?;
        let plain = bytes.len();
        add_durations(&mut bytes);
        let session = match builder()?.commit_from_memory(&bytes) {
            Ok(session) => session,
            Err(error) => {
                crate::protocol::log(&format!(
                    "warn: Kokoro model has no duration output ({error}); mouth timing spreads phonemes instead"
                ));
                builder()?
                    .commit_from_memory(&bytes[..plain])
                    .with_context(|| format!("load {}", model.display()))?
            }
        };
        drop(bytes);
        Ok(Self {
            session,
            vocab,
            pack,
            frontend: crate::frontend::English::default(),
        })
    }

    pub fn synthesize(&mut self, text: &str, speed: i32, options: &RunOptions) -> Result<Clip> {
        let phonemes = self.frontend.phonemes(text)?;
        self.from_phonemes(&phonemes, speed, options)
    }

    pub fn from_phonemes(
        &mut self,
        phonemes: &str,
        speed: i32,
        options: &RunOptions,
    ) -> Result<Clip> {
        let (kept, samples, durations) = self.run(phonemes, speed, options)?;
        let timeline = durations
            .and_then(|durations| kokoro_timeline(&kept, &durations, &samples, 24000))
            .unwrap_or_else(|| timeline(&samples, 24000, &kept));
        Ok(Clip {
            samples,
            rate: 24000,
            phonemes: kept,
            timeline,
        })
    }

    /// The phonemes Kokoro took, its waveform at 24 kHz, and the frames it gave each token,
    /// when the model can report them: the padding token on each end included.
    fn run(
        &mut self,
        phonemes: &str,
        speed: i32,
        options: &RunOptions,
    ) -> Result<(String, Vec<f32>, Option<Vec<i64>>)> {
        let kept: String = phonemes
            .chars()
            .filter(|c| self.vocab.contains_key(c))
            .take(510.min(self.pack.len() / 256 - 1))
            .collect();
        let mut ids = vec![0_i64];
        ids.extend(kept.chars().map(|c| self.vocab[&c]));
        let length = ids.len() - 1;
        ids.push(0);
        if length == 0 {
            return Ok((kept, Vec::new(), None));
        }
        let tokens = ids.len();
        let style = self.pack[length * 256..(length + 1) * 256].to_vec();
        let outputs=self.session.run_with_options(ort::inputs!["input_ids"=>Tensor::from_array(([1,ids.len()],ids))?,"style"=>Tensor::from_array(([1,256],style))?,"speed"=>Tensor::from_array(([1],vec![(speed as f32/100.).clamp(0.5,2.)]))?],options)?;
        let data = outputs[0].try_extract_tensor::<f32>()?.1;
        ensure!(
            data.len() <= 24000 * 60 && data.iter().all(|s| s.is_finite()),
            "invalid Kokoro waveform"
        );
        let durations = outputs
            .get(DURATIONS)
            .and_then(|d| d.try_extract_tensor::<i64>().ok())
            .map(|(_, d)| d.to_vec())
            .filter(|d| d.len() == tokens && d.iter().all(|f| *f >= 0));
        Ok((kept, data.to_vec(), durations))
    }
}

/// Kokoro's tensor of whole frames per input token, after its speed scaling.
const DURATIONS: &str = "/encoder/Gather_output_0";

/// Kokoro's decoder writes 600 samples at 24 kHz for each frame of a token's duration.
const KOKORO_FRAME: f64 = 600. / 24000.;

/// How far Kokoro's audio runs ahead of its duration frames, at every speed: shifted by this, its
/// vowel tokens hold the loudest, most periodic audio and its voiceless stops the quietest.
const KOKORO_LEAD: f64 = 2. * KOKORO_FRAME;

/// How far before its token the first shape may open to meet the audio's onset.
const FIRST_REACH: f64 = 0.25;

/// Adds Kokoro's per-token durations to `model`, an ONNX model's bytes, as a graph output. A
/// protobuf message that appears twice merges, so a trailing graph holding only that output
/// joins the model's own graph.
fn add_durations(model: &mut Vec<u8>) {
    fn field(number: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![number << 3 | 2];
        let mut n = body.len();
        while n >= 0x80 {
            out.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend_from_slice(body);
        out
    }
    // ValueInfoProto { name, type: TypeProto { tensor_type: { elem_type: INT64 } } }
    let mut output = field(1, DURATIONS.as_bytes());
    output.extend(field(2, &field(1, &[0x08, 7])));
    model.extend(field(7, &field(12, &output)));
}

/// Mouth shapes over `samples`, from the frames Kokoro gave each token of `phonemes`,
/// `durations`, padding included, moved [`KOKORO_LEAD`] earlier to where it is heard. Every sound
/// starts where its token does, and a stressed vowel where its stress mark does, as Kokoro voices
/// the vowel through the mark; a length mark or word space holds the shape before it.
/// Kokoro lays a pause on the sound before it, so the shape before a clause break or the end
/// closes where its audio goes quiet, and a clause break long enough to show rests the mouth.
/// `None` when the durations do not fit the phonemes.
fn kokoro_timeline(
    phonemes: &str,
    durations: &[i64],
    samples: &[f32],
    rate: u32,
) -> Option<Vec<(f64, f64, u8)>> {
    let chars: Vec<char> = phonemes.chars().collect();
    if durations.len() != chars.len() + 2 || rate == 0 {
        return None;
    }
    let step = (rate as usize / 100).max(1);
    let frame = step as f64 / f64::from(rate);
    let loud: Vec<bool> = samples
        .chunks(step)
        .map(|f| (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt() > 0.01)
        .collect();
    let length = samples.len() as f64 / f64::from(rate);
    let close = |span: &mut (f64, f64, u8)| {
        let first = (span.0 / frame) as usize;
        let heard = (first..loud.len())
            .take_while(|&k| (k as f64) * frame < span.1)
            .filter(|&k| loud[k])
            .last()
            .map_or(span.0, |k| (k + 1) as f64 * frame);
        span.1 = heard.max(span.0 + 1. / 30.).min(span.1);
    };
    let at = |frames: i64| (frames as f64 * KOKORO_FRAME - KOKORO_LEAD).min(length);
    let mut spans: Vec<(f64, f64, u8)> = Vec::new();
    let mut frames = durations[0];
    let mut stress: Option<f64> = None;
    for (&c, &count) in chars.iter().zip(&durations[1..]) {
        let (start, end) = (at(frames), at(frames + count));
        frames += count;
        if "ˈˌ".contains(c) {
            stress.get_or_insert(start);
            continue;
        }
        let start = stress.take().unwrap_or(start);
        let pause = c == '\n' || ",.;:!?—…".contains(c);
        if pause && let Some(last) = spans.last_mut().filter(|last| touches(last.1, start)) {
            close(last);
        }
        if end > start {
            let rest = pause && end - start >= 2. / 30.;
            match (sound(c, false, false), spans.last_mut()) {
                (Some((mouth, ..)), Some(last)) if last.2 == mouth && touches(last.1, start) => {
                    last.1 = end;
                }
                (Some((mouth, ..)), _) => spans.push((start, end, mouth)),
                (None, Some(last)) if !rest && touches(last.1, start) => last.1 = end,
                (None, _) => {}
            }
        }
    }
    open(&mut spans, length);
    if let Some(last) = spans.last_mut() {
        close(last);
    }
    // Kokoro's leading padding often runs past where the first sound is already heard, more so
    // when it speaks slowly; the first shape opens with the audio.
    if let (Some(first), Some(heard)) = (spans.first_mut(), loud.iter().position(|l| *l)) {
        let heard = heard as f64 * frame;
        if heard < first.0 && first.0 - heard <= FIRST_REACH {
            first.0 = heard;
        }
    }
    Some(hold(spans))
}

/// Starts the shapes Kokoro put before the audio at its start. A lip seal there keeps its own
/// length, so a short padding never skips the opening seal; any other shape keeps its end, and
/// one that ends before the audio is dropped.
fn open(spans: &mut Vec<(f64, f64, u8)>, length: f64) {
    while let Some(first) = spans.first_mut().filter(|first| first.0 < 0.) {
        if first.2 == 1 {
            first.1 = first.1.max(first.1 - first.0).min(length);
        }
        first.0 = 0.;
        if first.1 <= 0. {
            spans.remove(0);
            continue;
        }
        let end = first.1;
        for span in &mut spans[1..] {
            span.0 = span.0.max(end);
        }
        spans.retain(|span| span.1 > span.0);
    }
}

/// `spans` with every shape shorter than one 30 Hz audio packet held by the shape before it,
/// so each shape that remains starts where Kokoro put it and every packet samples it. A lip
/// seal neither holds a sound nor is held: a short sound after one, or at the very start, joins
/// the shape after it unless that is a seal too.
fn hold(spans: Vec<(f64, f64, u8)>) -> Vec<(f64, f64, u8)> {
    let short = |s: &(f64, f64, u8)| s.2 != 1 && s.1 - s.0 < 1. / 30. - 1e-9;
    let mut held: Vec<(f64, f64, u8)> = Vec::new();
    let mut waiting: Option<(f64, f64, u8)> = None;
    for span in spans {
        let span = match waiting.take() {
            Some(early) if span.2 != 1 && touches(early.1, span.0) => (early.0, span.1, span.2),
            Some(early) => {
                held.push(early);
                span
            }
            None => span,
        };
        match held.last_mut() {
            Some(last) if last.2 == span.2 && touches(last.1, span.0) => last.1 = span.1,
            Some(last) if last.2 != 1 && short(&span) && touches(last.1, span.0) => {
                last.1 = span.1;
            }
            _ if short(&span) => waiting = Some(span),
            _ => held.push(span),
        }
    }
    held.extend(waiting);
    held
}

pub enum Engine {
    Kokoro(Box<Kokoro>),
    Espeak,
}

impl Engine {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Kokoro(_) => "kokoro",
            Self::Espeak => "espeak-ng",
        }
    }

    pub fn load(settings: &Settings, assets: &Path) -> Result<Self> {
        match settings.engine.as_str() {
            "kokoro" => Ok(Self::Kokoro(Box::new(Kokoro::new(settings, assets)?))),
            "espeak-ng" => Ok(Self::Espeak),
            other => anyhow::bail!("unknown TTS engine {other}"),
        }
    }

    pub fn synthesize(
        &mut self,
        text: &str,
        settings: &Settings,
        options: &RunOptions,
    ) -> Result<Clip> {
        if let Self::Kokoro(kokoro) = self {
            return kokoro.synthesize(text, settings.speed, options);
        }
        let wpm = (175. * settings.speed as f64 / 100.).round_ties_even() as i32;
        let pitch = settings
            .pitch
            .saturating_mul(4)
            .saturating_add(50)
            .clamp(0, 99);
        let bytes = crate::process::output(
            Command::new("espeak-ng").args([
                "--stdout",
                "-v",
                &settings.voice,
                "-s",
                &wpm.to_string(),
                "-p",
                &pitch.to_string(),
                "--stdin",
            ]),
            text.as_bytes(),
            Duration::from_secs(30),
            24000 * 60 * 2 + 65536,
        )?;
        let (rate, samples) = espeak_pcm(bytes)?;
        let phonemes = espeak_phonemes(text, &settings.voice, wpm, pitch);
        let timeline = espeak_timeline(&samples, rate, &phonemes, pitch);
        Ok(Clip {
            samples,
            rate,
            phonemes,
            timeline,
        })
    }
}

/// eSpeak's IPA for `text`, for mouth timing; empty when eSpeak cannot run.
pub fn espeak_phonemes(text: &str, voice: &str, wpm: i32, pitch: i32) -> String {
    let ipa = crate::process::output(
        Command::new("espeak-ng").args([
            "-q",
            "--ipa",
            "-v",
            voice,
            "-s",
            &wpm.to_string(),
            "-p",
            &pitch.to_string(),
            "--stdin",
        ]),
        text.as_bytes(),
        Duration::from_secs(10),
        65536,
    )
    .unwrap_or_default();
    String::from_utf8_lossy(&ipa).into_owned()
}

/// A mouth shape, its length relative to a stressed vowel, and how it sounds.
type Sound = (u8, f64, Kind);

/// How a sound shows in the audio, for aligning sounds to it.
#[derive(Clone, Copy, PartialEq)]
#[repr(usize)]
enum Kind {
    Vowel,
    LipStop,
    VoicedLipStop,
    LipNasal,
    Nasal,
    Stop,
    VoicedStop,
    Liquid,
    Other,
    /// The silence a stop closes on before its burst; the mouth keeps the sound before it.
    Closure,
    /// A voiced stop's closure: a quiet low murmur, or silence once the voicing dies.
    Murmur,
}

// `Kind::ALL[kind as usize]` must be `kind`, so the frame costs index the right statistics.
const _: () = {
    let mut i = 0;
    while i < Kind::ALL.len() {
        assert!(Kind::ALL[i] as usize == i);
        i += 1;
    }
};

impl Kind {
    /// Every kind, in declaration order, so `kind as usize` indexes it.
    const ALL: [Self; 11] = [
        Self::Vowel,
        Self::LipStop,
        Self::VoicedLipStop,
        Self::LipNasal,
        Self::Nasal,
        Self::Stop,
        Self::VoicedStop,
        Self::Liquid,
        Self::Other,
        Self::Closure,
        Self::Murmur,
    ];

    fn of(c: char) -> Self {
        match c {
            c if VOWELS.contains(c) => Self::Vowel,
            'p' => Self::LipStop,
            'b' => Self::VoicedLipStop,
            'm' | 'ɱ' => Self::LipNasal,
            'n' | 'ŋ' => Self::Nasal,
            't' | 'k' | 'ʔ' | 'ɾ' => Self::Stop,
            'd' | 'g' | 'ɡ' => Self::VoicedStop,
            'l' | 'ɹ' | 'r' | 'w' | 'j' | 'ɫ' => Self::Liquid,
            _ => Self::Other,
        }
    }

    /// Mean and spread of a frame's level (dB under the speech's loud level), zero-crossing
    /// rate and low-band share (dB), measured from eSpeak's phone events at 105-210 WPM; the
    /// stops' and the murmur's at both pitch 50 and the voice's pitch 62.
    fn frames(self) -> [(f64, f64); 3] {
        match self {
            Self::Vowel => [(-6.29, 10.03), (0.125, 0.049), (-2.29, 0.94)],
            Self::LipStop => [(-25.26, 11.62), (0.099, 0.063), (-1.61, 1.18)],
            Self::VoicedLipStop => [(-12.38, 6.34), (0.063, 0.043), (-1.01, 0.70)],
            Self::LipNasal => [(-10.07, 6.65), (0.067, 0.039), (-0.83, 0.79)],
            Self::Nasal => [(-10.15, 8.51), (0.064, 0.040), (-0.72, 0.76)],
            Self::Stop => [(-22.63, 11.86), (0.294, 0.165), (-5.46, 3.51)],
            Self::VoicedStop => [(-20.16, 7.87), (0.128, 0.115), (-1.77, 1.76)],
            Self::Liquid => [(-6.57, 6.19), (0.103, 0.054), (-1.39, 0.85)],
            Self::Other => [(-17.36, 7.48), (0.255, 0.171), (-5.09, 4.99)],
            Self::Closure => [(-35., 12.), (0.1, 0.1), (-1., 2.)],
            Self::Murmur => [(-14.58, 5.50), (0.053, 0.038), (-0.89, 0.65)],
        }
    }

    /// How unlike this sound a frame is: its negative log likelihood.
    fn cost(self, frame: &[f64; 3]) -> f64 {
        let cost = self
            .frames()
            .iter()
            .zip(frame)
            .map(|((mean, spread), x)| 0.5 * ((x - mean) / spread).powi(2) + spread.ln())
            .sum();
        match self {
            Self::Murmur => Self::Closure.cost(frame).min(cost),
            _ => cost,
        }
    }
}

const VOWELS: &str = "aɑæʌɐeɛəɜɚᵻᵊɘiɪyoɔɒuʊAIOWY";

/// The mouth shape and relative length of one IPA symbol, if it is a sound. Lengths are
/// relative to a stressed vowel, from eSpeak's own phone durations: lips seal only briefly for
/// /b p/, unstressed vowels take about half a stressed one and a diphthong's glide a third.
fn sound(c: char, stressed: bool, glide: bool) -> Option<Sound> {
    let mouth = match c {
        'm' | 'b' | 'p' | 'ɱ' => 1,
        'f' | 'v' => 7,
        c if "aɑæʌɐaIW".contains(c) => 2,
        c if "eɛəɜɚᵻᵊɘAkgŋhxɡ".contains(c) => 3,
        c if "iɪjytdnlszθðɾɫʔ".contains(c) => 4,
        c if "oɔɒOY".contains(c) => 5,
        c if "uʊwɹrʃʒʤʧɥ".contains(c) => 6,
        _ => return None,
    };
    let length = match c {
        c if VOWELS.contains(c) && glide => 0.3,
        c if VOWELS.contains(c) && stressed => 1.,
        c if VOWELS.contains(c) => 0.52,
        'm' | 'ɱ' | 'n' | 'ŋ' => 0.8,
        'b' | 'p' => 0.32,
        't' | 'd' | 'k' | 'g' | 'ɡ' | 'ɾ' | 'ʔ' => 0.36,
        _ => 0.54,
    };
    Some((mouth, length, Kind::of(c)))
}

/// Whether two times are the same boundary.
fn touches(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// For each silence centred at `pauses`, the clause it ends, if any: the order-preserving
/// pairing nearest to where an even spread of the sounds would place each clause break. A
/// silence further than `reach` from every break it could take is left inside its clause, so a
/// break the voice did not pause on never pulls a pause from elsewhere in the speech.
fn matched_breaks(
    clauses: &[Vec<Sound>],
    pauses: &[f64],
    start: f64,
    end: f64,
    reach: f64,
) -> Vec<Option<usize>> {
    let weights: Vec<f64> = clauses
        .iter()
        .map(|c| c.iter().map(|s| s.1).sum())
        .collect();
    let total: f64 = weights.iter().sum();
    let mut done = 0.;
    let expected: Vec<f64> = weights[..weights.len() - 1]
        .iter()
        .map(|w| {
            done += w;
            start + done / total * (end - start)
        })
        .collect();
    let (p, b) = (pauses.len(), expected.len());
    // cost[i][j]: the first i pauses placed among the first j breaks, each pause either paired
    // with a break at its distance or left unpaired at `reach`.
    let mut cost = vec![vec![0.; b + 1]; p + 1];
    for i in 1..=p {
        cost[i][0] = i as f64 * reach;
        for j in 1..=b {
            let paired = cost[i - 1][j - 1] + (pauses[i - 1] - expected[j - 1]).abs();
            cost[i][j] = cost[i][j - 1].min(cost[i - 1][j] + reach).min(paired);
        }
    }
    let mut pairs = vec![None; p];
    let (mut i, mut j) = (p, b);
    while i > 0 {
        if j > 0 && touches(cost[i][j], cost[i][j - 1]) {
            j -= 1;
        } else if j > 0
            && touches(
                cost[i][j],
                cost[i - 1][j - 1] + (pauses[i - 1] - expected[j - 1]).abs(),
            )
        {
            pairs[i - 1] = Some(j - 1);
            i -= 1;
            j -= 1;
        } else {
            i -= 1;
        }
    }
    pairs
}

/// Mouth shapes over `samples`, from `phonemes` spread across the voiced audio. Each clause
/// break in the phonemes (eSpeak's line breaks, or punctuation) takes one of the longest
/// silences, so a pause never drags the sounds around it out of step.
pub fn timeline(samples: &[f32], rate: u32, phonemes: &str) -> Vec<(f64, f64, u8)> {
    mouth_timeline(samples, rate, phonemes, false)
}

/// [`timeline`] for eSpeak's own audio at `pitch`, with each clause's sounds aligned to where
/// its audio shows them. Only eSpeak's voice has measured frame statistics, and only near the
/// pitches they were fit at; other voices and pitches keep the spread.
pub fn espeak_timeline(
    samples: &[f32],
    rate: u32,
    phonemes: &str,
    pitch: i32,
) -> Vec<(f64, f64, u8)> {
    mouth_timeline(samples, rate, phonemes, FITTED_PITCH.contains(&pitch))
}

/// The eSpeak pitches the frame statistics were fit at, 50 and 62, with a little margin.
const FITTED_PITCH: std::ops::RangeInclusive<i32> = 46..=66;

fn mouth_timeline(
    samples: &[f32],
    rate: u32,
    phonemes: &str,
    aligned: bool,
) -> Vec<(f64, f64, u8)> {
    const PAUSE_FRAMES: usize = 8;
    // How far a silence may sit from where a clause break is expected and still be its pause.
    const PAUSE_REACH: f64 = 0.25;
    const PAUSE_SHARE: f64 = 0.2;
    let step = (rate as usize / 100).max(1);
    let loud: Vec<bool> = samples
        .chunks(step)
        .map(|frame| (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt() > 0.01)
        .collect();
    let (Some(first), Some(last)) = (loud.iter().position(|l| *l), loud.iter().rposition(|l| *l))
    else {
        return Vec::new();
    };
    let seconds = |frame: usize| (frame * step).min(samples.len()) as f64 / f64::from(rate);

    // Sounds, split into clauses wherever the phonemes break.
    let mut clauses: Vec<Vec<Sound>> = vec![Vec::new()];
    // eSpeak and Misaki mark stress just before the stressed vowel. A clause lengthens its last
    // stressed vowel and what follows it, as speech slows into a pause.
    let lengthen = |clause: &mut Vec<Sound>, nucleus: Option<usize>| {
        if let Some(nucleus) = nucleus {
            clause[nucleus].1 *= 1.55;
            clause[nucleus + 1..].iter_mut().for_each(|s| s.1 *= 1.3);
        }
    };
    let (mut stressed, mut vowel, mut nucleus) = (false, false, None);
    for c in phonemes.chars() {
        let clause = clauses.last_mut().unwrap();
        if "ˈˌ".contains(c) {
            stressed = true;
        } else if "ːˑ".contains(c) {
            if let Some(s) = clause.last_mut() {
                s.1 += 0.25;
            }
        } else if let Some(sound) = sound(c, stressed, vowel) {
            vowel = VOWELS.contains(c);
            if vowel && stressed {
                nucleus = Some(clause.len());
            }
            stressed &= !vowel;
            clause.push(sound);
        } else {
            vowel = false;
            if (c == '\n' || ",.;:!?—…".contains(c)) && !clause.is_empty() {
                lengthen(clause, nucleus.take());
                clauses.push(Vec::new());
            }
        }
    }
    lengthen(clauses.last_mut().unwrap(), nucleus);
    clauses.retain(|c| !c.is_empty());
    if clauses.is_empty() {
        return Vec::new();
    }

    // The longest silences inside the speech, in order, at most one per clause break.
    let mut pauses: Vec<(usize, usize)> = Vec::new();
    let mut at = first;
    while at <= last {
        let end = (at..=last).find(|&f| loud[f]).unwrap_or(last + 1);
        if end - at >= PAUSE_FRAMES {
            pauses.push((at, end));
        }
        at = end + 1;
    }
    pauses.sort_by_key(|(a, b)| std::cmp::Reverse(b - a));
    pauses.truncate(clauses.len() - 1);
    pauses.sort_unstable();
    let centres: Vec<f64> = pauses
        .iter()
        .map(|&(a, b)| (seconds(a) + seconds(b)) / 2.)
        .collect();
    let (from, to) = (seconds(first), seconds(last + 1));
    let reach = PAUSE_REACH.max(PAUSE_SHARE * (to - from));
    let breaks = matched_breaks(&clauses, &centres, from, to, reach);

    // Each paired break ends a stretch of voiced audio; unpaired ones share their neighbours'.
    let mut groups: Vec<(usize, usize, Vec<Sound>)> = vec![(first, 0, Vec::new())];
    for (index, clause) in clauses.into_iter().enumerate() {
        groups.last_mut().unwrap().2.extend(clause);
        if let Some(pause) = breaks.iter().position(|b| *b == Some(index)) {
            let (a, b) = pauses[pause];
            groups.last_mut().unwrap().1 = a;
            groups.push((b, 0, Vec::new()));
        }
    }
    groups.last_mut().unwrap().1 = last + 1;

    // With `aligned`, the sounds in each stretch follow the audio: a stop's closure, a nasal's
    // murmur and a vowel's loudness pull each sound's edges to where it is heard.
    let frames = if aligned {
        features(samples, rate, step)
    } else {
        Vec::new()
    };
    let mut spans: Vec<(f64, f64, u8)> = Vec::new();
    for (from, to, sounds) in groups {
        let total = sounds.iter().map(|s| s.1).sum::<f64>();
        let width = (to - from) as f64;
        let expected: Vec<f64> = sounds.iter().map(|s| s.1 / total * width).collect();
        let mut push = |a: f64, b: f64, mouth: u8| match spans.last_mut() {
            Some(last) if last.2 == mouth && touches(last.1, a) => last.1 = b,
            _ => spans.push((a, b, mouth)),
        };
        if let Some(aligned) = aligned
            .then(|| align(&sounds, &expected, &frames[from..to]))
            .flatten()
        {
            let mut at = from;
            for (mouth, length) in aligned {
                push(seconds(at), seconds(at + length), mouth);
                at += length;
            }
        } else {
            let (from, to) = (seconds(from), seconds(to));
            let mut at = from;
            for (mouth, w, _) in sounds {
                let next = at + w * (to - from) / total;
                push(at, next, mouth);
                at = next;
            }
        }
    }
    settle(spans)
}

/// `spans` with shapes shorter than two 30 Hz frames joined to a neighbour. A lip seal neither
/// absorbs a sound nor is absorbed: the lips close for the seal alone.
fn settle(spans: Vec<(f64, f64, u8)>) -> Vec<(f64, f64, u8)> {
    let mut merged: Vec<(f64, f64, u8)> = Vec::new();
    for span in spans {
        let short = |s: &(f64, f64, u8)| s.1 - s.0 < 2. / 30.;
        match merged.last_mut() {
            Some(last)
                if last.2 != 1
                    && span.2 != 1
                    && touches(last.1, span.0)
                    && (short(&span) || short(last)) =>
            {
                if span.1 - span.0 > last.1 - last.0 {
                    last.2 = span.2;
                }
                last.1 = span.1;
            }
            _ => merged.push(span),
        }
        let n = merged.len();
        if n > 1 && merged[n - 2].2 == merged[n - 1].2 && touches(merged[n - 2].1, merged[n - 1].0)
        {
            merged[n - 2].1 = merged[n - 1].1;
            merged.pop();
        }
    }
    merged
}

/// Per frame of `step` samples: level in dB under the speech's loud level, zero-crossing rate,
/// and the share of energy below about 800 Hz in dB.
fn features(samples: &[f32], rate: u32, step: usize) -> Vec<[f64; 3]> {
    let k = 1. - (-2. * std::f64::consts::PI * 800. / f64::from(rate)).exp();
    let mut low = 0.;
    let mut frames: Vec<[f64; 3]> = samples
        .chunks(step)
        .map(|frame| {
            let (mut energy, mut low_energy, mut crossings) = (1e-10, 1e-10, 0.);
            for (j, &s) in frame.iter().enumerate() {
                let s = f64::from(s);
                low += k * (s - low);
                energy += s * s;
                low_energy += low * low;
                if j > 0 && (s >= 0.) != (frame[j - 1] >= 0.) {
                    crossings += 1.;
                }
            }
            let n = frame.len() as f64;
            [
                10. * (energy / n).log10(),
                crossings / n,
                10. * (low_energy / energy).log10(),
            ]
        })
        .collect();
    let mut levels: Vec<f64> = frames.iter().map(|f| f[0]).collect();
    levels.sort_by(f64::total_cmp);
    let loud = levels[(levels.len() * 9 / 10).min(levels.len().saturating_sub(1))];
    for frame in &mut frames {
        frame[0] = (frame[0] - loud).max(-60.);
    }
    frames
}

/// The frames each sound takes across `frames`, with its mouth: the segmentation that best fits
/// how each frame sounds while keeping lengths near `expected`. A stop after the first sound
/// may close first: up to 250 ms keeping the mouth before it, or before /b p/ up to half the
/// seal's expected length with the lips already closed. A lip seal takes at most 1.5 times its
/// expected length and any sound at most 800 ms. Each sound's end stays within half a second of
/// where `expected` puts it, so time and memory grow only linearly with the stretch. `None`
/// when no such segmentation exists.
fn align(sounds: &[Sound], expected: &[f64], frames: &[[f64; 3]]) -> Option<Vec<(u8, usize)>> {
    const STRAY: f64 = 16.;
    const BAND: f64 = 50.;
    const CLOSURE_FRAMES: usize = 25;
    const LONGEST_FRAMES: usize = 80;
    // A lip seal may stretch only this far past its expected length, and the closure before
    // /b p/, which shows closed lips, this share of it, so a seal never swallows a vowel the
    // audio gives no cue to end it before.
    const SEAL_STRETCH: f64 = 1.5;
    const LIP_CLOSURE: f64 = 0.5;
    if sounds.is_empty() || sounds.len() > frames.len() {
        return None;
    }
    // (mouth, kind, expected frames, most frames), with a closure before every stop but the
    // first sound.
    let mut steps: Vec<(u8, Kind, f64, usize)> = Vec::new();
    for (i, (&(mouth, _, kind), &length)) in sounds.iter().zip(expected).enumerate() {
        let length = length.max(0.5);
        let most = |share: f64| (length * share).ceil() as usize;
        let closure = match kind {
            Kind::VoicedLipStop | Kind::VoicedStop => Kind::Murmur,
            _ => Kind::Closure,
        };
        match kind {
            Kind::LipStop | Kind::VoicedLipStop if i > 0 => {
                steps.push((1, closure, 0., most(LIP_CLOSURE)));
            }
            // After a lip seal the closure takes the stop's own mouth: the lips open onto
            // /d g t k/ as the tongue closes, so the seal never holds through the closure.
            Kind::Stop | Kind::VoicedStop if i > 0 => {
                let before = match sounds[i - 1].0 {
                    1 => mouth,
                    before => before,
                };
                steps.push((before, closure, 0., CLOSURE_FRAMES));
            }
            _ => {}
        }
        let longest = match kind {
            Kind::LipStop | Kind::VoicedLipStop | Kind::LipNasal => most(SEAL_STRETCH),
            _ => most(3.) + 2,
        };
        steps.push((mouth, kind, length, longest.clamp(1, LONGEST_FRAMES)));
    }
    let (n, f) = (steps.len(), frames.len());
    let mut sums = vec![[0.; Kind::ALL.len()]; f + 1];
    for t in 0..f {
        for (k, kind) in Kind::ALL.iter().enumerate() {
            sums[t + 1][k] = sums[t][k] + kind.cost(&frames[t]);
        }
    }
    // Per step, the first frame its end may fall on, then each such end's best cost and the
    // length that reached it.
    let mut rows: Vec<(usize, Vec<(f64, usize)>)> = vec![(0, vec![(0., 0)])];
    let best = |rows: &[(usize, Vec<(f64, usize)>)], i: usize, t: usize| {
        let (lo, row) = &rows[i];
        t.checked_sub(*lo)
            .and_then(|at| row.get(at))
            .map_or(f64::INFINITY, |c| c.0)
    };
    let mut due = 0.;
    for i in 1..=n {
        let (_, kind, length, longest) = steps[i - 1];
        let closure = matches!(kind, Kind::Closure | Kind::Murmur);
        due += length;
        let k = kind as usize;
        let shortest = usize::from(!closure);
        let lo = ((due - BAND).max(0.) as usize).min(f);
        let hi = ((due + BAND).min(f as f64) as usize).max(lo);
        let row = (lo..=hi)
            .map(|t| {
                let mut row = (f64::INFINITY, 0);
                for d in shortest..=longest.min(t) {
                    let before = best(&rows, i - 1, t - d);
                    if before.is_infinite() {
                        continue;
                    }
                    let stray = if closure {
                        0.
                    } else {
                        STRAY * (d as f64 / length).ln().powi(2)
                    };
                    let total = before + sums[t][k] - sums[t - d][k] + stray;
                    if total < row.0 {
                        row = (total, d);
                    }
                }
                row
            })
            .collect();
        rows.push((lo, row));
    }
    if best(&rows, n, f).is_infinite() {
        return None;
    }
    let mut aligned = vec![(0, 0); n];
    let mut t = f;
    for i in (1..=n).rev() {
        let length = rows[i].1[t - rows[i].0].1;
        aligned[i - 1] = (steps[i - 1].0, length);
        t -= length;
    }
    aligned.retain(|(_, length)| *length > 0);
    Some(aligned)
}

fn espeak_pcm(bytes: Vec<u8>) -> Result<(u32, Vec<f32>)> {
    let reader = hound::WavReader::new(Cursor::new(bytes))?;
    let rate = reader.spec().sample_rate;
    ensure!(
        reader.spec().channels == 1 && reader.spec().bits_per_sample == 16,
        "eSpeak WAV must be mono s16"
    );
    // eSpeak cannot seek stdout to finalize RIFF/data sizes. Hound locates
    // and validates the PCM chunk; the captured buffer bounds its real size.
    let declared_samples = reader.len() as usize;
    let cursor = reader.into_inner();
    let data = cursor
        .get_ref()
        .get(cursor.position() as usize..)
        .context("eSpeak PCM data offset")?;
    ensure!(data.len() % 2 == 0, "partial eSpeak PCM sample");
    let samples: Vec<f32> = data
        .as_chunks::<2>()
        .0
        .iter()
        .take(declared_samples)
        .map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.)
        .collect();
    Ok((rate, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouth_timing_uses_voiced_windows_instead_of_isolated_peaks() {
        let mut audio = vec![0.; 720];
        audio[0] = 0.02;
        audio[240..480].fill(0.02);
        assert_eq!(timeline(&audio, 24000, "k"), vec![(0.01, 0.02, 3)]);
    }

    fn voiced(spans: &[(f64, f64)], length: f64) -> Vec<f32> {
        let mut audio = vec![0.; (length * 24000.) as usize];
        for (a, b) in spans {
            audio[(a * 24000.) as usize..(b * 24000.) as usize].fill(0.1);
        }
        audio
    }

    fn seals(spans: &[(f64, f64, u8)]) -> Vec<(f64, f64)> {
        spans
            .iter()
            .filter(|s| s.2 == 1)
            .map(|s| ((s.0 * 1e3).round(), (s.1 * 1e3).round()))
            .collect()
    }

    #[test]
    fn a_clause_break_takes_the_pause_instead_of_spreading_sounds_across_it() {
        // "pˈɑː" for 0.3 s, a 0.4 s pause, then "mˈiː" for 0.3 s.
        let audio = voiced(&[(0.1, 0.4), (0.8, 1.1)], 1.2);
        let spans = timeline(&audio, 24000, "pˈɑː\nmˈiː");
        assert_eq!(seals(&spans), [(100., 143.), (800., 888.)]);
        assert!(spans.iter().all(|s| s.1 <= 0.4 || s.0 >= 0.8), "{spans:?}");
    }

    #[test]
    fn a_pause_the_phonemes_do_not_mark_stays_inside_the_clause() {
        let audio = voiced(&[(0.1, 0.4), (0.8, 1.1)], 1.2);
        let spans = timeline(&audio, 24000, "pˈɑː mˈiː");
        assert_eq!(spans.first().map(|s| s.0), Some(0.1));
        assert_eq!(spans.last().map(|s| s.1), Some(1.1));
    }

    #[test]
    fn a_gap_far_from_an_unpaused_comma_stays_inside_its_clause() {
        // The comma after "pˈɑː" gets no pause; the only gap sits late in the second clause.
        let audio = voiced(&[(0.10, 1.10), (1.19, 1.40)], 1.5);
        let spans = timeline(&audio, 24000, "pˈɑː, mˈiː tˈuː mˈoʊ");
        let first_seal = seals(&spans)[1];
        assert!((350. ..=550.).contains(&first_seal.0), "{spans:?}");
        assert!(spans.iter().any(|s| s.2 == 2 && s.1 < 0.6), "{spans:?}");
    }

    /// Audio from `(from, to, vowel)` pieces: a loud voice with formant partials for a vowel,
    /// a quiet low murmur for a lip seal, silence elsewhere.
    fn voice(pieces: &[(f64, f64, bool)], length: f64) -> Vec<f32> {
        let sine = |t: f64, hz: f64| (t * 2. * std::f64::consts::PI * hz).sin() as f32;
        (0..(length * 24000.) as usize)
            .map(|i| {
                let t = i as f64 / 24000.;
                match pieces.iter().find(|(a, b, _)| (*a..*b).contains(&t)) {
                    Some((_, _, true)) => {
                        0.1 * sine(t, 180.) + 0.15 * sine(t, 720.) + 0.1 * sine(t, 1260.)
                    }
                    Some((_, _, false)) => 0.04 * sine(t, 120.),
                    None => 0.,
                }
            })
            .collect()
    }

    #[test]
    fn an_espeak_clause_break_takes_the_pause_and_seals_end_where_the_audio_opens() {
        // /p/ 0.10-0.13 then its vowel; a 0.4 s pause; /m/ murmur 0.80-0.86 then its vowel.
        let audio = voice(
            &[
                (0.10, 0.13, false),
                (0.13, 0.40, true),
                (0.80, 0.86, false),
                (0.86, 1.10, true),
            ],
            1.2,
        );
        let spans = espeak_timeline(&audio, 24000, "pˈɑː\nmˈiː", 62);
        let seals = seals(&spans);
        assert_eq!(seals.len(), 2, "{spans:?}");
        assert_eq!((seals[0].0, seals[1].0), (100., 800.), "{spans:?}");
        assert!((120. ..=150.).contains(&seals[0].1), "{spans:?}");
        assert!((850. ..=880.).contains(&seals[1].1), "{spans:?}");
        assert!(spans.iter().all(|s| s.1 <= 0.4 || s.0 >= 0.8), "{spans:?}");
    }

    #[test]
    fn an_espeak_lip_seal_closes_through_its_closure_after_a_long_vowel() {
        // A long vowel, a 50 ms closure, a quiet low 40 ms release, then a short vowel: an even
        // spread would seal well before the closure.
        let audio = voice(
            &[(0.1, 0.6, true), (0.65, 0.69, false), (0.69, 0.85, true)],
            1.,
        );
        let seal = seals(&espeak_timeline(&audio, 24000, "ˈɑːpɑ", 62))[0];
        assert!((600. ..=660.).contains(&seal.0), "{seal:?}");
        assert!((670. ..=710.).contains(&seal.1), "{seal:?}");
    }

    #[test]
    fn an_espeak_voiced_lip_seal_closes_through_its_murmur() {
        // /aɪ/, /n/'s murmur, a close /i/ as low and dull as a nasal, then /b/'s 90 ms murmur
        // and /ɜː/. The murmur reads as nasal too, but the seal closes through it.
        let sine = |t: f64, hz: f64| (t * 2. * std::f64::consts::PI * hz).sin() as f32;
        let audio: Vec<f32> = (0..24000)
            .map(|i| {
                let t = f64::from(i) / 24000.;
                match t {
                    t if (0.1..0.4).contains(&t) || (0.66..0.9).contains(&t) => {
                        0.1 * sine(t, 180.) + 0.15 * sine(t, 720.) + 0.1 * sine(t, 1260.)
                    }
                    t if (0.48..0.57).contains(&t) => 0.12 * sine(t, 220.) + 0.02 * sine(t, 900.),
                    t if (0.4..0.66).contains(&t) => 0.04 * sine(t, 120.),
                    _ => 0.,
                }
            })
            .collect();
        let seal = seals(&espeak_timeline(&audio, 24000, "tˈaɪnibˈɜː", 62))[0];
        assert!((550. ..=600.).contains(&seal.0), "{seal:?}");
        assert!((640. ..=690.).contains(&seal.1), "{seal:?}");
    }

    #[test]
    fn an_espeak_nasal_seal_ends_where_a_following_tongue_stop_closes() {
        // /m/'s murmur runs on through a voiced closure: /d/'s murmur must not keep the lips
        // sealed any longer than /t/'s closure does.
        let audio = voice(
            &[(0.1, 0.4, true), (0.4, 0.58, false), (0.6, 0.85, true)],
            1.,
        );
        let length = |phonemes| {
            let seal = seals(&espeak_timeline(&audio, 24000, phonemes, 62))[0];
            seal.1 - seal.0
        };
        let (md, mt) = (length("ˈɑːmdɑ"), length("ˈɑːmtɑ"));
        assert!(md <= mt + 1., "/md/ {md} ms, /mt/ {mt} ms");
    }

    #[test]
    fn an_espeak_pitch_outside_the_fitted_range_keeps_the_spread() {
        let audio = voice(
            &[(0.1, 0.6, true), (0.65, 0.69, false), (0.69, 0.85, true)],
            1.,
        );
        assert_eq!(
            espeak_timeline(&audio, 24000, "ˈɑːpɑ", 80),
            timeline(&audio, 24000, "ˈɑːpɑ")
        );
        assert_ne!(
            espeak_timeline(&audio, 24000, "ˈɑːpɑ", 62),
            timeline(&audio, 24000, "ˈɑːpɑ")
        );
    }

    #[test]
    fn an_espeak_lip_seal_stays_near_its_spread_length_without_cues() {
        // The spread gives /p/ 43 ms and /m/ 88 ms here; audio with no cues may stretch neither
        // past twice that.
        let span = |t: f64| (0.1..0.4).contains(&t) || (0.8..1.1).contains(&t);
        type Wave = fn(f64) -> f32;
        let inputs: [(&str, Wave); 3] = [
            ("constant", |_| 0.1),
            (
                "square",
                |t| if (t * 180.).fract() < 0.5 { 0.1 } else { -0.1 },
            ),
            ("tone", |t| {
                0.3 * (t * 2. * std::f64::consts::PI * 180.).sin() as f32
            }),
        ];
        for (name, wave) in inputs {
            let audio: Vec<f32> = (0..28800)
                .map(|i| i as f64 / 24000.)
                .map(|t| if span(t) { wave(t) } else { 0. })
                .collect();
            let spans = espeak_timeline(&audio, 24000, "pˈɑː\nmˈiː", 62);
            let lengths: Vec<f64> = seals(&spans).iter().map(|s| s.1 - s.0).collect();
            assert_eq!(lengths.len(), 2, "{name}: {spans:?}");
            assert!(lengths[0] <= 86. && lengths[1] <= 176., "{name}: {spans:?}");
        }
    }

    #[test]
    fn a_lip_seal_never_takes_over_the_vowel_after_it() {
        let audio = voiced(&[(0.1, 0.6)], 0.7);
        let spans = timeline(&audio, 24000, "bɹˈɪŋ");
        // /b/ is a brief closure; the short /ɹ/ after it joins the vowel, not the seal.
        let seal = spans[0];
        assert_eq!(seal.2, 1);
        assert!(seal.1 - seal.0 < 0.06, "{spans:?}");
        assert_ne!(spans[1].2, 1);
    }

    #[test]
    fn an_unstressed_vowel_is_shorter_than_a_stressed_one() {
        let audio = voiced(&[(0.0, 1.0)], 1.0);
        let spans = timeline(&audio, 24000, "ˈɑːpə");
        let length = |m: u8| spans.iter().find(|s| s.2 == m).map(|s| s.1 - s.0).unwrap();
        assert!(length(2) > 2. * length(3), "{spans:?}");
    }

    #[test]
    fn streaming_wav_placeholder_length_uses_only_captured_pcm() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 22050,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
            writer.write_sample(1234_i16).unwrap();
            writer.write_sample(-4321_i16).unwrap();
            writer.finalize().unwrap();
        }
        let mut bytes = cursor.into_inner();
        bytes[4..8].copy_from_slice(&0x7ffff024_u32.to_le_bytes());
        let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 4;
        bytes[data..data + 4].copy_from_slice(&0x7ffff000_u32.to_le_bytes());
        let (rate, samples) = espeak_pcm(bytes).unwrap();
        assert_eq!(rate, 22050);
        assert_eq!(samples, vec![1234. / 32768., -4321. / 32768.]);
    }

    #[test]
    fn kokoro_needs_an_explicit_folder() {
        let unset = Kokoro::new(&Settings::default(), Path::new("/"))
            .err()
            .unwrap()
            .to_string();
        assert!(unset.contains("assistant.tts_model is not set"), "{unset}");
        let settings = Settings {
            model: std::env::temp_dir(),
            ..Settings::default()
        };
        let empty = Kokoro::new(&settings, Path::new("/"))
            .err()
            .unwrap()
            .to_string();
        assert!(
            empty.contains("has no model.onnx and tokenizer.json"),
            "{empty}"
        );
    }

    fn heard(seconds: f64) -> Vec<f32> {
        vec![0.5; (seconds * 24000.) as usize]
    }

    /// `heard` after `quiet` seconds of silence.
    fn heard_after(quiet: f64, seconds: f64) -> Vec<f32> {
        let mut samples = vec![0.; (quiet * 24000.) as usize];
        samples.extend(heard(seconds - quiet));
        samples
    }

    /// [`kokoro_timeline`] with the padding lengthened by Kokoro's lead, so the times expected
    /// are those of the tokens as written.
    fn kokoro(phonemes: &str, durations: &[i64], samples: &[f32]) -> Vec<(f64, f64, u8)> {
        let mut durations = durations.to_vec();
        durations[0] += (KOKORO_LEAD / KOKORO_FRAME).round() as i64;
        kokoro_timeline(phonemes, &durations, samples, 24000).unwrap()
    }

    fn near(spans: &[(f64, f64, u8)], expected: &[(f64, f64, u8)]) -> bool {
        spans.len() == expected.len()
            && spans
                .iter()
                .zip(expected)
                .all(|(a, b)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9 && a.2 == b.2)
    }

    #[test]
    fn a_kokoro_token_is_heard_two_frames_before_its_durations_place_it() {
        let spans = kokoro_timeline("ma", &[4, 4, 4, 0], &heard_after(0.05, 1.), 24000).unwrap();
        assert!(
            near(&spans, &[(0.05, 0.15, 1), (0.15, 0.25, 2)]),
            "{spans:?}"
        );
    }

    #[test]
    fn an_opening_lip_seal_after_a_short_padding_keeps_its_own_length() {
        let spans = kokoro_timeline("pa", &[1, 1, 4, 0], &heard(1.), 24000).unwrap();
        assert!(
            near(&spans, &[(0., 0.025, 1), (0.025, 0.1, 2)]),
            "{spans:?}"
        );
    }

    #[test]
    fn an_opening_vowel_opens_with_the_audio_before_its_padding_ends() {
        // At slow speeds Kokoro's padding runs on after the first vowel is already heard.
        let spans = kokoro("ˌIb", &[18, 3, 4, 2, 0], &heard_after(0.3, 1.));
        assert!(
            near(&spans, &[(0.3, 0.625, 2), (0.625, 0.675, 1)]),
            "{spans:?}"
        );
    }

    #[test]
    fn a_first_shape_reaches_back_only_a_little_for_the_audio() {
        let spans = kokoro("a", &[24, 4, 0], &heard(1.));
        assert!(near(&spans, &[(0.6, 0.7, 2)]), "{spans:?}");
    }

    #[test]
    fn a_kokoro_shape_before_a_pause_closes_where_its_audio_goes_quiet() {
        let mut samples = heard(0.2);
        samples.resize(12000, 0.);
        let spans = kokoro("ta.", &[0, 4, 12, 4, 0], &samples);
        assert!(near(&spans, &[(0., 0.1, 4), (0.1, 0.2, 2)]), "{spans:?}");
        let mut samples = heard(0.1);
        samples.resize(12000, 0.);
        let spans = kokoro("at.", &[0, 4, 8, 2, 0], &samples);
        assert!(
            near(&spans, &[(0., 0.1, 2), (0.1, 0.1 + 1. / 30., 4)]),
            "{spans:?}"
        );
    }

    #[test]
    fn a_kokoro_stressed_vowel_starts_at_its_stress_mark_and_a_word_space_holds() {
        let spans = kokoro("tˈa sa", &[0, 2, 3, 4, 4, 3, 4, 0], &heard(1.));
        let expected = [
            (0., 0.05, 4),
            (0.05, 0.325, 2),
            (0.325, 0.4, 4),
            (0.4, 0.5, 2),
        ];
        assert!(near(&spans, &expected), "{spans:?}");
    }

    #[test]
    fn a_kokoro_lip_seal_opens_into_its_stressed_vowel_at_the_stress_mark() {
        let spans = kokoro("mˈa", &[2, 4, 3, 6, 2], &heard_after(0.05, 1.));
        assert!(
            near(&spans, &[(0.05, 0.15, 1), (0.15, 0.375, 2)]),
            "{spans:?}"
        );
    }

    #[test]
    fn a_long_kokoro_clause_break_rests_and_a_short_one_holds() {
        let long = kokoro("a,a", &[0, 4, 4, 4, 0], &heard(1.));
        assert!(near(&long, &[(0., 0.1, 2), (0.2, 0.3, 2)]), "{long:?}");
        let short = kokoro("a,a", &[0, 4, 2, 4, 0], &heard(1.));
        assert!(near(&short, &[(0., 0.25, 2)]), "{short:?}");
    }

    #[test]
    fn a_kokoro_sound_shorter_than_a_packet_is_held_but_a_lip_seal_stays() {
        let spans = kokoro("atpa", &[0, 4, 1, 1, 4, 0], &heard(1.));
        let expected = [(0., 0.125, 2), (0.125, 0.15, 1), (0.15, 0.25, 2)];
        assert!(near(&spans, &expected), "{spans:?}");
    }

    #[test]
    fn a_short_kokoro_sound_after_a_lip_seal_joins_the_next_shape() {
        let spans = kokoro("pta", &[0, 2, 1, 4, 0], &heard(1.));
        assert!(
            near(&spans, &[(0., 0.05, 1), (0.05, 0.175, 2)]),
            "{spans:?}"
        );
    }

    #[test]
    fn a_stressed_vowel_between_lip_seals_keeps_its_stress_time() {
        // "pˈʌmp": Kokoro gives the stress mark more frames than the vowel itself.
        let spans = kokoro("pˈʌmp", &[0, 2, 2, 1, 2, 2, 0], &heard(1.));
        assert!(
            near(
                &spans,
                &[(0., 0.05, 1), (0.05, 0.125, 2), (0.125, 0.225, 1)]
            ),
            "{spans:?}"
        );
    }

    #[test]
    fn kokoro_timing_stops_at_the_end_of_the_audio() {
        let spans = kokoro("ma", &[0, 4, 40, 0], &heard(0.5));
        assert!(near(&spans, &[(0., 0.1, 1), (0.1, 0.5, 2)]), "{spans:?}");
    }

    #[test]
    fn kokoro_durations_that_do_not_fit_the_phonemes_give_no_timeline() {
        assert!(kokoro_timeline("ab", &[0, 1, 1], &heard(1.), 24000).is_none());
        assert!(kokoro_timeline("ab", &[0, 1, 1, 1, 0], &heard(1.), 24000).is_none());
    }

    #[test]
    fn the_durations_output_merges_into_the_model_graph() {
        let mut model = vec![1, 2];
        add_durations(&mut model);
        let name = DURATIONS.len() as u8;
        let mut expected = vec![1, 2, 0x3a, name + 10, 0x62, name + 8, 0x0a, name];
        expected.extend_from_slice(DURATIONS.as_bytes());
        expected.extend_from_slice(&[0x12, 4, 0x0a, 2, 0x08, 7]);
        assert_eq!(model, expected);
    }
}
