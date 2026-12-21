//! Search by meaning (spec 036, task 9; ADR 0034): a small embedding
//! model run inside the server, turning a text into numbers whose cosine with
//! another text's says how near the two are in meaning, whatever words they
//! use.
//!
//! Two models are known (spec 148, part E), and the folder's `config.json`
//! says which one it holds by its `model_type`:
//!
//! - IBM's granite-embedding-97m-multilingual-r2 (Apache-2.0), 384 numbers,
//!   the default the help was measured on;
//! - Qwen3-Embedding-0.6B (Apache-2.0), 1024 numbers, or the first 512 of them
//!   (the model is trained for Matryoshka truncation), read last-token-first
//!   and with an instruction in front of a query and nothing in front of a
//!   record.
//!
//! Both are run by candle on the CPU. Their three files are read from a folder
//! its operator names (`XLARGE_MEANING_MODEL`), each checked against the
//! SHA-256 this build was measured with: a file that is not the one measured
//! is refused, never half-trusted. Nothing is fetched while the server runs;
//! the files ship inside the image, and `just meaning-model` and
//! `just meaning-model-qwen3` fetch them once on the machine that builds it.
//!
//! The platform knows only `help::Embedder`; this crate is kept apart so that
//! no module builds candle.

mod modernbert;
mod qwen3;

use std::path::Path;

use candle_core::{DType, Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use sha2::{Digest, Sha256};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::help::{ModelId, Nearness};

/// The default model, as its makers name it.
pub const NAME: &str = "ibm-granite/granite-embedding-97m-multilingual-r2";

/// The revision measured (Hugging Face, 2026-05-18).
pub const REVISION: &str = "835ad14087e140460703cf0fae09f97d469d65c2";

/// How many numbers a granite vector has: the model's hidden size, and part of
/// what says two vectors may be compared (spec 148, part E).
pub const DIMENSION: usize = 384;

/// Its files, and the SHA-256 each was measured with.
pub const FILES: [(&str, &str); 3] = [
    (
        "config.json",
        "de948b0bdc6f356afad7a84b276d8dd7e7fe10fb9add1bb5e610621c28e41ebc",
    ),
    (
        "model.safetensors",
        "f3ea88b230492811046145513710e76b4cc8c2ad49e8708da0e7247e548903be",
    ),
    (
        "tokenizer.json",
        "4f2842d568e2724370aec203652a42ac783c7937f8347a1a2cc7506d71f1582f",
    ),
];

/// The second model (spec 148, part E), as its makers name it.
pub const QWEN3_NAME: &str = "Qwen/Qwen3-Embedding-0.6B";

/// The revision measured (Hugging Face, 2026-10-24).
pub const QWEN3_REVISION: &str = "97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3";

/// The width it is trained at, before a Matryoshka truncation.
pub const QWEN3_DIMENSION: usize = 1024;

/// The widths `--dimension` may take for Qwen3 (spec 148, part E).
pub const QWEN3_WIDTHS: [usize; 2] = [512, 1024];

/// Its files, and the SHA-256 each was measured with.
pub const QWEN3_FILES: [(&str, &str); 3] = [
    (
        "config.json",
        "b5bf1f51fc45be473a54718cef92448d90a1be001bf9b9a44b8c7f10a19feaa9",
    ),
    (
        "model.safetensors",
        "0437e45c94563b09e13cb7a64478fc406947a93cb34a7e05870fc8dcd48e23fd",
    ),
    (
        "tokenizer.json",
        "def76fb086971c7867b829c23a26261e38d9d74e02139253b38aeb9df8b4b50a",
    ),
];

/// The longest text read, in tokens: a help article's title and first
/// paragraph fit, and a question is far shorter.
const LONGEST: usize = 512;

/// The instruction in front of a query for Qwen3, as its model card gives it
/// (spec 148, part E). A record is embedded with nothing in front.
const QUERY_INSTRUCTION: &str =
    "Instruct: Given a search query, retrieve relevant records\nQuery: ";

/// Which model a folder holds, by the `model_type` of its `config.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Granite,
    Qwen3,
}

enum Encoder {
    Granite(modernbert::ModernBert),
    Qwen3(qwen3::Qwen3),
}

/// The model, loaded.
pub struct Model {
    family: Family,
    encoder: Encoder,
    tokenizer: tokenizers::Tokenizer,
    id: ModelId,
    /// The arithmetic the weights and states are kept in: f32 for granite,
    /// f16 or f32 for Qwen3 (its file is bf16 either way).
    dtype: DType,
}

fn refused(why: impl std::fmt::Display) -> AppError {
    AppError::internal("meaning.unreadable").with("because", why.to_string())
}

fn checked(folder: &Path, files: [(&str, &str); 3]) -> Result<()> {
    for (file, measured) in files {
        let bytes =
            std::fs::read(folder.join(file)).map_err(|err| refused(format!("{file}: {err}")))?;
        let found = hex::encode(Sha256::digest(&bytes));
        if found != measured {
            return Err(AppError::internal("meaning.not_the_model_measured")
                .with("file", file)
                .with("found", found));
        }
    }
    Ok(())
}

/// The family a folder says it holds, read before anything else is trusted;
/// the checksum of that same `config.json` is what makes the word final.
fn family_of(folder: &Path) -> Result<Family> {
    #[derive(serde::Deserialize)]
    struct Only {
        model_type: String,
    }
    let config: Only = serde_json::from_str(
        &std::fs::read_to_string(folder.join("config.json")).map_err(refused)?,
    )
    .map_err(refused)?;
    match config.model_type.as_str() {
        "modernbert" => Ok(Family::Granite),
        "qwen3" => Ok(Family::Qwen3),
        other => Err(AppError::internal("meaning.unknown_model").with("model_type", other)),
    }
}

/// How wide a vector is: the model's own, or a Matryoshka prefix of Qwen3's
/// that the model was measured at.
fn width_of(family: Family, asked: Option<usize>) -> Result<usize> {
    match (family, asked) {
        (Family::Granite, None) | (Family::Granite, Some(DIMENSION)) => Ok(DIMENSION),
        (Family::Granite, Some(other)) => Err(AppError::internal("meaning.bad_dimension")
            .with("dimension", other.to_string())
            .with("model", NAME)),
        (Family::Qwen3, None) => Ok(QWEN3_DIMENSION),
        (Family::Qwen3, Some(width)) if QWEN3_WIDTHS.contains(&width) => Ok(width),
        (Family::Qwen3, Some(other)) => Err(AppError::internal("meaning.bad_dimension")
            .with("dimension", other.to_string())
            .with("model", QWEN3_NAME)),
    }
}

/// The arithmetic type Qwen3's weights and states are kept in. Candle's CPU
/// matmul knows f16 and f32, not bf16 (measured on candle-core 0.11.0); the
/// file is bf16 either way and is widened as it is read. f16 is the default:
/// measured on an Apple-silicon laptop, it answers within 0.9995 cosine of f32 and takes half
/// the memory and about half the time (spec 148, part E).
fn dtype_of(asked: Option<&str>) -> Result<DType> {
    let asked = asked
        .map(str::to_string)
        .or_else(|| std::env::var("XLARGE_MEANING_DTYPE").ok())
        .unwrap_or_else(|| "f16".to_string());
    match asked.trim().to_ascii_lowercase().as_str() {
        "f32" => Ok(DType::F32),
        "f16" => Ok(DType::F16),
        other => Err(AppError::internal("meaning.bad_dtype").with("dtype", other)),
    }
}

impl Model {
    /// Read the model from a folder, its files checked first. The family is
    /// the folder's own `model_type`; the width is the model's measured one.
    pub fn open(folder: &Path) -> Result<Self> {
        Self::open_with(folder, None, None)
    }

    /// The same, at one of the widths this model was measured at, and in one
    /// arithmetic type (Qwen3 only; granite is f32 as it always was).
    // unsafe_code: candle memory-maps the safetensors weights, and mapping a file is unsafe.
    #[allow(unsafe_code)]
    pub fn open_with(folder: &Path, dimension: Option<usize>, dtype: Option<&str>) -> Result<Self> {
        let family = family_of(folder)?;
        let width = width_of(family, dimension)?;
        let device = Device::Cpu;
        match family {
            Family::Granite => {
                checked(folder, FILES)?;
                let config: modernbert::Config = serde_json::from_str(
                    &std::fs::read_to_string(folder.join("config.json")).map_err(refused)?,
                )
                .map_err(refused)?;
                // SAFETY: `checked` just read `model.safetensors` whole and
                // matched its measured checksum, so the path is a regular
                // file. Candle maps it read-only for the life of this
                // process, and the server does not write that file while the
                // model is loaded.
                let weights = unsafe {
                    VarBuilder::from_mmaped_safetensors(
                        &[folder.join("model.safetensors")],
                        DType::F32,
                        &device,
                    )
                }
                .map_err(refused)?;
                let encoder = modernbert::ModernBert::load(weights, &config).map_err(refused)?;
                let tokenizer = tokenizer(folder)?;
                tracing::info!(
                    model = NAME,
                    revision = REVISION,
                    "search by meaning is ready"
                );
                Ok(Self {
                    family,
                    encoder: Encoder::Granite(encoder),
                    tokenizer,
                    id: ModelId::new(NAME, REVISION, width),
                    dtype: DType::F32,
                })
            }
            Family::Qwen3 => {
                checked(folder, QWEN3_FILES)?;
                let config: qwen3::Config = serde_json::from_str(
                    &std::fs::read_to_string(folder.join("config.json")).map_err(refused)?,
                )
                .map_err(refused)?;
                let dtype = dtype_of(dtype)?;
                // SAFETY: `checked` just read `model.safetensors` whole and
                // matched its measured checksum, so the path is a regular
                // file. Candle maps it read-only for the life of this
                // process, and the server does not write that file while the
                // model is loaded.
                let weights = unsafe {
                    VarBuilder::from_mmaped_safetensors(
                        &[folder.join("model.safetensors")],
                        dtype,
                        &device,
                    )
                }
                .map_err(refused)?;
                let encoder = qwen3::Qwen3::load(weights, &config).map_err(refused)?;
                let tokenizer = tokenizer(folder)?;
                tracing::info!(
                    model = QWEN3_NAME,
                    revision = QWEN3_REVISION,
                    dimension = width,
                    dtype = ?dtype,
                    "search by meaning is ready"
                );
                Ok(Self {
                    family,
                    encoder: Encoder::Qwen3(encoder),
                    tokenizer,
                    id: ModelId::new(QWEN3_NAME, QWEN3_REVISION, width),
                    dtype,
                })
            }
        }
    }

    /// The model as a stored vector names it: its name, its revision and the
    /// length of every vector it makes.
    pub fn model_id(&self) -> ModelId {
        self.id.clone()
    }

    /// What the weights are stored as in the model's own file: granite is
    /// f32, Qwen3 is bf16 (spec 148, part E).
    pub fn weights_dtype(&self) -> &'static str {
        match self.family {
            Family::Granite => "f32",
            Family::Qwen3 => "bf16",
        }
    }

    /// What the arithmetic is actually done in: candle's CPU matmul knows f32
    /// and f16, not bf16, so a bf16 file is widened as it is read.
    pub fn compute_dtype(&self) -> &'static str {
        match self.dtype {
            DType::F16 => "f16",
            DType::F32 => "f32",
            _ => "other",
        }
    }

    /// A record's vector: the state the model was trained to read, made unit
    /// length (and cut to the width asked for, then made unit length again).
    pub fn embed(&self, text: &str) -> Result<Vec<Nearness>> {
        self.embed_with(text, false)
    }

    /// A query's vector: the same, with Qwen3's instruction in front. Granite
    /// has none, and is read exactly as a record is.
    pub fn embed_query(&self, text: &str) -> Result<Vec<Nearness>> {
        self.embed_with(text, true)
    }

    fn embed_with(&self, text: &str, query: bool) -> Result<Vec<Nearness>> {
        let failed = |err: &dyn std::fmt::Display| {
            AppError::internal("meaning.failed").with("because", err.to_string())
        };
        let text = if query && self.family == Family::Qwen3 {
            format!("{QUERY_INSTRUCTION}{text}")
        } else {
            text.to_string()
        };
        let encoded = self
            .tokenizer
            .encode(text, true)
            .map_err(|err| failed(&err))?;
        let tokens = encoded.get_ids();
        if tokens.is_empty() {
            return Err(
                AppError::internal("meaning.failed").with("because", "the text is no tokens")
            );
        }
        let device = Device::Cpu;
        let ids = Tensor::new(tokens, &device)
            .and_then(|ids| ids.unsqueeze(0))
            .map_err(|err| failed(&err))?;
        let states = match &self.encoder {
            Encoder::Granite(encoder) => {
                let mask = ids.ones_like().map_err(|err| failed(&err))?;
                encoder.forward(&ids, &mask)
            }
            Encoder::Qwen3(encoder) => encoder.forward(&ids),
        }
        .map_err(|err| failed(&err))?;
        let last = states.dims3().map_err(|err| failed(&err))?.1 - 1;
        let state = match self.family {
            // Granite is read at its first token, Qwen3 at its last.
            Family::Granite => states.i((0, 0)),
            Family::Qwen3 => states.i((0, last)),
        }
        .and_then(|state| state.to_dtype(DType::F32))
        .and_then(|state| state.to_vec1::<Nearness>())
        .map_err(|err| failed(&err))?;
        Ok(unit(state, self.id.dimension))
    }
}

fn tokenizer(folder: &Path) -> Result<tokenizers::Tokenizer> {
    let mut tokenizer =
        tokenizers::Tokenizer::from_file(folder.join("tokenizer.json")).map_err(refused)?;
    tokenizer.with_padding(None);
    tokenizer
        .with_truncation(Some(tokenizers::TruncationParams {
            max_length: LONGEST,
            ..Default::default()
        }))
        .map_err(refused)?;
    Ok(tokenizer)
}

/// A unit vector, cut to `dimension` first and made unit length again when the
/// model is one that is trained to be truncated (Matryoshka).
fn unit(vector: Vec<Nearness>, dimension: usize) -> Vec<Nearness> {
    let length = |values: &[Nearness]| {
        values
            .iter()
            .map(|x| x * x)
            .sum::<Nearness>()
            .sqrt()
            .max(1e-12)
    };
    let first = length(&vector);
    let mut vector: Vec<Nearness> = vector.into_iter().map(|x| x / first).collect();
    if dimension < vector.len() {
        vector.truncate(dimension);
        let again = length(&vector);
        for value in &mut vector {
            *value /= again;
        }
    }
    vector
}

impl xlarge_platform::help::Embedder for Model {
    fn embed(&self, text: &str) -> Result<Vec<Nearness>> {
        Model::embed(self, text)
    }

    fn embed_query(&self, text: &str) -> Result<Vec<Nearness>> {
        Model::embed_query(self, text)
    }

    fn model(&self) -> ModelId {
        self.model_id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_truncated_vector_is_made_unit_length_again() {
        let cut = unit(vec![3.0, 4.0, 0.0], 2);
        assert!((cut[0] - 0.6).abs() < 1e-6 && (cut[1] - 0.8).abs() < 1e-6);
        let whole = unit(vec![3.0, 4.0, 0.0], 3);
        assert!((whole[0] - 0.6).abs() < 1e-6 && (whole[1] - 0.8).abs() < 1e-6);
    }

    /// A Qwen3 folder's vector widths are the two the model was measured at;
    /// granite's is its own, and nothing else.
    #[test]
    fn a_width_is_the_model_own_or_one_it_was_measured_at() {
        assert_eq!(width_of(Family::Qwen3, None).unwrap(), QWEN3_DIMENSION);
        for width in QWEN3_WIDTHS {
            assert_eq!(width_of(Family::Qwen3, Some(width)).unwrap(), width);
        }
        assert!(width_of(Family::Qwen3, Some(768)).is_err());
        assert_eq!(width_of(Family::Granite, None).unwrap(), DIMENSION);
        assert!(width_of(Family::Granite, Some(512)).is_err());
    }

    // turkish-on-purpose: the queries are Turkish, and being understood across spellings is what is measured
    /// **The model reads a query near its paraphrase** (spec 148, part E).
    /// Needs the model, so it is ignored by default: set
    /// `XLARGE_QWEN3_MODEL` to its folder and run
    /// `cargo test -p xlarge-meaning -- --ignored`.
    #[test]
    #[ignore = "needs the model: XLARGE_QWEN3_MODEL=... cargo test -p xlarge-meaning -- --ignored"]
    fn a_query_is_near_its_paraphrase_and_far_from_another_record() {
        let folder = std::env::var("XLARGE_QWEN3_MODEL").expect("XLARGE_QWEN3_MODEL");
        let cosine = |a: &[Nearness], b: &[Nearness]| -> Nearness {
            a.iter().zip(b).map(|(x, y)| x * y).sum()
        };
        for width in QWEN3_WIDTHS {
            let model =
                Model::open_with(Path::new(&folder), Some(width), Some("f32")).expect("the model");
            assert_eq!(model.model_id().dimension, width);
            let asked = model
                .embed_query("kafeye latte teklifi hazırlamak istiyorum")
                .expect("a vector");
            let paraphrase = model
                .embed_query("Kafe için latte önerisi hazırla")
                .expect("a vector");
            let unrelated = model
                .embed("sondaj numunesinin pH değeri laboratuvarda ölçülür")
                .expect("a vector");
            let length = asked.iter().map(|x| x * x).sum::<Nearness>().sqrt();
            assert!((length - 1.0).abs() < 1e-3, "not a unit vector: {length}");
            let near = cosine(&asked, &paraphrase);
            let far = cosine(&asked, &unrelated);
            assert!(
                near > far + 0.05,
                "at {width}: paraphrase {near}, unrelated {far}"
            );
        }
    }

    // turkish-on-purpose: the queries are Turkish, and reading them the same in either arithmetic is what is measured
    /// **f16 answers what f32 does** (spec 148, part E): candle's CPU matmul
    /// knows both; this says whether the cheaper one is the same answer. Needs
    /// the model: `XLARGE_QWEN3_MODEL=... cargo test -p xlarge-meaning -- --ignored`.
    #[test]
    #[ignore = "needs the model: XLARGE_QWEN3_MODEL=... cargo test -p xlarge-meaning -- --ignored"]
    fn f16_answers_what_f32_does() {
        let folder = std::env::var("XLARGE_QWEN3_MODEL").expect("XLARGE_QWEN3_MODEL");
        let cosine = |a: &[Nearness], b: &[Nearness]| -> Nearness {
            a.iter().zip(b).map(|(x, y)| x * y).sum()
        };
        let width = 512;
        let mut widest = 1.0f32;
        let mut cheapest = f64::MAX;
        let mut dearest = 0.0f64;
        for dtype in ["f32", "f16"] {
            let model =
                Model::open_with(Path::new(&folder), Some(width), Some(dtype)).expect("the model");
            let reference = Model::open_with(Path::new(&folder), Some(width), Some("f32"))
                .expect("the model at f32");
            let texts = [
                "kafeye latte teklifi hazırlamak istiyorum",
                "sondaj numunesinin pH değeri laboratuvarda ölçülür",
                "İzmir'de un ve şeker satan toptancı",
            ];
            let mut took = Vec::new();
            for text in texts {
                let started = std::time::Instant::now();
                let mine = model.embed_query(text).expect("a vector");
                took.push(started.elapsed().as_secs_f64() * 1000.0);
                let theirs = reference.embed_query(text).expect("a vector");
                widest = widest.min(cosine(&mine, &theirs));
            }
            let mean = took.iter().sum::<f64>() / took.len() as f64;
            cheapest = cheapest.min(mean);
            dearest = dearest.max(mean);
            println!("{dtype}: cosine with f32 at least {widest:.6}, mean {mean:.1} ms");
        }
        assert!(widest > 0.999, "f16 moved the answer: {widest}");
        println!("f16/f32 mean ms: {cheapest:.1} to {dearest:.1}");
    }
}
