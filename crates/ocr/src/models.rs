//! The models, and running them.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use image::RgbImage;
use image::imageops::{self, FilterType};
use rten::Model;
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

use crate::Area;
use crate::find::{ink, spread};
use crate::page::{Eyes, Letter, Read, Steps};

/// A file that has to be installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct File {
    /// In the folder of the models.
    pub name: &'static str,
    /// Where it can be downloaded, always the same version.
    pub address: &'static str,
    pub size: u64,
    /// In hexadecimal digits.
    pub sha256: &'static str,
}

const FINDER: File = File {
    name: "find-v6-tiny.onnx",
    address: "https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_det_onnx/resolve/2ba1506c0380b8f0b03dd142459aac66d4421f6c/inference.onnx",
    size: 1_780_590,
    sha256: "193bab7a04fca699a6c82e6abb5b81bdb28177f0abd4062552b04908dafb19f8",
};
const LATIN: File = File {
    name: "latin-v6-small.onnx",
    address: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx",
    size: 21_159_378,
    sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
};
const LATIN_LETTERS: File = File {
    name: "latin-v6-small.yml",
    address: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.yml",
    size: 150_579,
    sha256: "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
};
/// PP-OCRv6 small too, with Korean added by somebody else.
const KOREAN: File = File {
    name: "korean-v6-small.onnx",
    address: "https://huggingface.co/atonlee/Qota-OCR/resolve/b3e644a61b307b55d82839016576cbee03670d58/onnx/model.onnx",
    size: 26_743_431,
    sha256: "27ccd15d20a753652273a49e36b75530477687738dd503edce5f4e2b819a4d36",
};
const KOREAN_LETTERS: File = File {
    name: "korean-v6-small.json",
    address: "https://huggingface.co/atonlee/Qota-OCR/resolve/b3e644a61b307b55d82839016576cbee03670d58/preprocessor_config.json",
    size: 333_099,
    sha256: "fffcd60e1d556f2529efeb026797bbea269951c0f633812852c2aa33aa42e460",
};

/// All that [`Models::open`] needs. Other models have other names here, so that those of
/// another version are never taken for these.
pub const FILES: [File; 5] = [FINDER, LATIN, LATIN_LETTERS, KOREAN, KOREAN_LETTERS];

/// Which letters to look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// Reads a text without Korean twice.
    Any,
    /// Reads every text once, but Latin letters a bit worse.
    Korean,
    /// Reads a text twice if the model for Latin leaves a part of it out, as it does
    /// with Korean. A short Korean word can still be read as something else.
    Latin,
}

#[derive(Debug)]
pub enum Error {
    /// This file is not installed.
    Missing(PathBuf),
    /// A model cannot be used, for this reason.
    Model(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Missing(path) => write!(f, "{} is missing", path.display()),
            Error::Model(why) => write!(f, "cannot use a model: {why}"),
        }
    }
}

impl std::error::Error for Error {}

fn failed(error: impl fmt::Display) -> Error {
    Error::Model(error.to_string())
}

pub struct Models {
    finder: Model,
    readers: Readers,
}

/// Those that a [`Script`] needs.
enum Readers {
    /// The one for Latin is better at a text without Korean.
    Any {
        korean: Reader,
        latin: Reader,
    },
    Korean(Reader),
    Latin {
        latin: Reader,
        korean: Reader,
    },
}

impl Models {
    /// `folder`: has [`FILES`], or those that `script` needs.
    pub fn open(folder: &Path, script: Script) -> Result<Models, Error> {
        let finder = model(folder, FINDER)?;
        let korean = || Reader::open(folder, KOREAN, KOREAN_LETTERS);
        let latin = || Reader::open(folder, LATIN, LATIN_LETTERS);
        let readers = match script {
            Script::Any => Readers::Any {
                korean: korean()?,
                latin: latin()?,
            },
            Script::Korean => Readers::Korean(korean()?),
            Script::Latin => Readers::Latin {
                latin: latin()?,
                korean: korean()?,
            },
        };
        Ok(Models { finder, readers })
    }
}

fn model(folder: &Path, file: File) -> Result<Model, Error> {
    let path = folder.join(file.name);
    if !path.exists() {
        return Err(Error::Missing(path));
    }
    Model::load_file(&path).map_err(|e| failed(format!("{}: {e}", path.display())))
}

/// A model that reads one line.
struct Reader {
    model: Model,
    /// What its outputs stand for; none for what is never on a screen that is meant,
    /// such as Chinese.
    letters: Vec<Option<char>>,
}

/// Besides ASCII and Korean.
const SIGNS: &str = "₩°…";

pub(crate) fn hangul(letter: char) -> bool {
    ('가'..='힣').contains(&letter)
}

/// Whether it can be in a text that was read.
pub(crate) fn known(letter: char) -> bool {
    letter.is_ascii() || hangul(letter) || SIGNS.contains(letter)
}

/// The height of a line that the readers were made for.
const HIGH: u32 = 48;
/// What is less likely than this is not possible.
pub(crate) const UNLIKELY: f32 = 1e-5;
/// The narrowest line that they were made for.
const NARROW: u32 = 320;

impl Reader {
    fn open(folder: &Path, file: File, letters: File) -> Result<Reader, Error> {
        let path = folder.join(letters.name);
        if !path.exists() {
            return Err(Error::Missing(path));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| failed(format!("{}: {e}", path.display())))?;
        let letters = match letters.name.ends_with(".json") {
            true => listed_in_json(&text),
            // The model adds one before for no letter, and the space behind.
            false => [vec![None], listed(&text), vec![Some(' ')]].concat(),
        };
        Ok(Reader {
            model: model(folder, file)?,
            letters: letters
                .into_iter()
                .map(|c| c.filter(|c| known(*c)))
                .collect(),
        })
    }

    fn read(&self, line: &RgbImage) -> Result<Read, Error> {
        let (width, height) = line.dimensions();
        let scaled = (width * HIGH).div_ceil(height).max(16);
        let wide = scaled.max(NARROW);
        let sized = imageops::resize(line, scaled, HIGH, FilterType::Triangle);
        let input = input(&sized, (wide, HIGH), |_, value| value / 127.5 - 1.0);
        let output: NdTensor<f32, 3> = run(&self.model, input)?;
        let [_, steps, outputs] = output.shape();
        if outputs != self.letters.len() {
            return Err(failed("it has other letters than its list"));
        }
        let values = output
            .data()
            .expect("the output of a model is in one piece");
        let mut likely = Vec::with_capacity(steps);
        let (mut letters, mut confidence, mut last) = (Vec::new(), 1.0_f32, 0);
        for (step, row) in values.chunks_exact(outputs).enumerate() {
            let known = |i: usize| i == 0 || self.letters[i].is_some();
            let best = (0..outputs).filter(|&i| known(i));
            let best = best.max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap_or(0);
            let possible = (0..outputs).filter(|&i| known(i) && row[i] > UNLIKELY);
            likely.push(possible.map(|i| (self.letters[i], row[i].ln())).collect());
            if best != last
                && let Some(letter) = self.letters[best]
            {
                let across = (step as f32 + 0.5) / steps as f32 * wide as f32 / scaled as f32;
                letters.push(Letter {
                    letter,
                    at: (across * width as f32).min(width as f32),
                });
                confidence = confidence.min(row[best]);
            }
            last = best;
        }
        Ok(Read {
            letters,
            confidence,
            steps: Steps {
                wide: width as f32 * wide as f32 / (scaled * steps as u32) as f32,
                likely,
            },
        })
    }
}

fn has_korean(read: &Read) -> bool {
    read.letters.iter().any(|l| hangul(l.letter))
}

/// How far a letter reaches to either side of its middle, as a share of the height of
/// its line.
const REACH: f32 = 0.45;
/// The columns of pixels with ink that no letter reaches, as a share of the same: from
/// here on a part of the line was left out.
const LEFT_OUT: f32 = 0.1;

/// Reads `line` with the model for `latin`, and with the one for `korean` if the first
/// leaves a part of it out.
fn latin_first(
    line: &RgbImage,
    latin: impl Fn(&RgbImage) -> Result<Read, Error>,
    korean: impl Fn(&RgbImage) -> Result<Read, Error>,
) -> Result<Read, Error> {
    let read = latin(line)?;
    let high = line.height() as f32;
    let letters = || read.letters.iter().filter(|l| !l.letter.is_whitespace());
    let ink = ink(line, false);
    let has_ink = |x: usize| {
        ink.iter()
            .skip(x)
            .step_by(line.width() as usize)
            .any(|&i| i)
    };
    let is_reached = |x: usize| letters().any(|l| (l.at - x as f32).abs() <= REACH * high);
    let columns = 0..line.width() as usize;
    let left_out = columns.filter(|&x| has_ink(x) && !is_reached(x)).count();
    if (left_out as f32) < LEFT_OUT * high {
        return Ok(read);
    }
    let again = korean(line)?;
    Ok(if has_korean(&again) { again } else { read })
}

/// The list in the description of a model, which has a letter per line. None for what
/// is more than one character.
fn listed(description: &str) -> Vec<Option<char>> {
    let lines = description.lines();
    let lines = lines.skip_while(|l| l.trim() != "character_dict:").skip(1);
    let items = lines.map_while(|l| l.strip_prefix("  - "));
    items
        .map(|item| {
            let quoted = |q| item.strip_prefix(q)?.strip_suffix(q);
            let item = match item {
                "''''" => "'",
                _ => quoted('\'').or_else(|| quoted('"')).unwrap_or(item),
            };
            let mut letters = item.chars();
            letters.next().filter(|_| letters.next().is_none())
        })
        .collect()
}

/// The channels one after the other, blue first, in a picture of this `size` with
/// nothing at its right and lower edge.
fn input(
    picture: &RgbImage,
    (width, height): (u32, u32),
    value: impl Fn(usize, f32) -> f32,
) -> NdTensor<f32, 4> {
    let (width, height) = (width as usize, height as usize);
    let mut values = vec![0.0; 3 * height * width];
    for (x, y, pixel) in picture.enumerate_pixels() {
        for channel in 0..3 {
            let at = (channel * height + y as usize) * width + x as usize;
            values[at] = value(channel, pixel[2 - channel].into());
        }
    }
    NdTensor::from_data([1, 3, height, width], values)
}

fn run<const N: usize>(model: &Model, input: NdTensor<f32, 4>) -> Result<NdTensor<f32, N>, Error> {
    let output = model.run_one(input.view().into(), None).map_err(failed)?;
    output
        .try_into()
        .map_err(|_| failed("its output has another shape"))
}

/// How sure the finder has to be of a pixel, and of all of a text.
const PIXEL: f32 = 0.3;
const TEXT: f32 = 0.6;
/// Fewer pixels than this are no text.
const SPECK: usize = 6;
/// The finder marks the core of a text; the text is larger by this share of it.
const CORE: f32 = 1.5;

impl Eyes for Models {
    fn find(&self, picture: &RgbImage) -> Result<Vec<Area>, Error> {
        // The finder halves its input five times.
        let whole = |size: u32| (size as f32 / 32.0).round().max(1.0) as u32 * 32;
        let (width, height) = (whole(picture.width()), whole(picture.height()));
        let sized = match picture.dimensions() == (width, height) {
            true => None,
            false => Some(imageops::resize(
                picture,
                width,
                height,
                FilterType::Triangle,
            )),
        };
        let (mean, deviation) = ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
        let input = input(
            sized.as_ref().unwrap_or(picture),
            (width, height),
            |c, v| (v / 255.0 - mean[c]) / deviation[c],
        );
        let output: NdTensor<f32, 4> = run(&self.finder, input)?;
        let sure = output
            .data()
            .expect("the output of a model is in one piece");
        Ok(blobs(sure, width as usize)
            .into_iter()
            .map(|core| {
                let Area {
                    width: w,
                    height: h,
                    ..
                } = core;
                let more = (w * h) as f32 * CORE / (2 * (w + h)) as f32;
                let across = |at: f32| at.max(0.0) * picture.width() as f32 / width as f32;
                let down = |at: f32| at.max(0.0) * picture.height() as f32 / height as f32;
                let (x, y) = (core.x as f32, core.y as f32);
                let (right, bottom) = (core.right() as f32, core.bottom() as f32);
                Area::between(
                    (across(x - more) as u32, down(y - more) as u32),
                    (
                        (across(right + more) as u32).min(picture.width()),
                        (down(bottom + more) as u32).min(picture.height()),
                    ),
                )
            })
            .collect())
    }

    fn read(&self, lines: &[RgbImage]) -> Result<Vec<Read>, Error> {
        each(lines, |line| match &self.readers {
            Readers::Any { korean, latin } => {
                let read = korean.read(line)?;
                match has_korean(&read) {
                    true => Ok(read),
                    false => latin.read(line),
                }
            }
            Readers::Korean(korean) => korean.read(line),
            Readers::Latin { latin, korean } => {
                latin_first(line, |l| latin.read(l), |l| korean.read(l))
            }
        })
    }
}

/// Boxes around what hangs together in a picture that is `width` wide.
fn blobs(sure: &[f32], width: usize) -> Vec<Area> {
    let mut seen = vec![false; sure.len()];
    let mut found = Vec::new();
    for start in 0..sure.len() {
        let mut sum = 0.0;
        let belongs = |at: usize| {
            let belongs = sure[at] > PIXEL;
            sum += if belongs { sure[at] } else { 0.0 };
            belongs
        };
        if let Some((area, count)) = spread(&mut seen, width, start, belongs)
            && count >= SPECK
            && sum / count as f32 >= TEXT
        {
            found.push(area);
        }
    }
    found
}

/// Lines that are read at the same time. One alone does not use all processors.
const AT_ONCE: usize = 4;

/// `work` on each of `lines`, in their order.
fn each(
    lines: &[RgbImage],
    work: impl Fn(&RgbImage) -> Result<Read, Error> + Sync,
) -> Result<Vec<Read>, Error> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(lines.len()));
    thread::scope(|scope| {
        for _ in 0..AT_ONCE.min(lines.len()) {
            scope.spawn(|| {
                while let i = next.fetch_add(1, Ordering::Relaxed)
                    && let Some(line) = lines.get(i)
                {
                    let read = work(line);
                    done.lock()
                        .expect("no thread panics with it")
                        .push((i, read));
                }
            });
        }
    });
    let mut done = done.into_inner().expect("no thread panics with it");
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, read)| read).collect()
}

/// The same from a description in JSON. It has all outputs of the model, also `blank` for
/// no letter. Nothing if it has no such list.
fn listed_in_json(description: &str) -> Vec<Option<char>> {
    let description: serde_json::Value = serde_json::from_str(description).unwrap_or_default();
    let list = description["character_list"].as_array();
    let letter = |item: &serde_json::Value| {
        let mut letters = item.as_str()?.chars();
        letters.next().filter(|_| letters.next().is_none())
    };
    list.into_iter().flatten().map(letter).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::tests::write;

    #[test]
    fn the_letters_can_be_listed_in_json() {
        let description =
            r#"{"size": 48, "character_list": ["blank", "!", "\"", "가", "ab", "0", " "]}"#;
        let expected = [
            None,
            Some('!'),
            Some('"'),
            Some('가'),
            None,
            Some('0'),
            Some(' '),
        ];
        assert_eq!(listed_in_json(description), expected);
        assert_eq!(listed_in_json("{}"), []);
    }

    #[test]
    fn the_letters_are_listed_one_per_line() {
        let description = "PostProcess:\n  - Other:\n  character_dict:\n  - '!'\n  - \"'\"\n  - ''''\n  - $\n  - \\\n  - 가\n  - ab\n  - '0'\nLater:\n  - x\n";
        let expected = ['!', '\'', '\'', '$', '\\', '가', '?', '0'];
        let expected = expected.map(|c| (c != '?').then_some(c));
        assert_eq!(listed(description), expected);
    }

    #[test]
    fn a_text_is_what_hangs_together_and_is_sure() {
        let picture = "
            ..........
            .888..4444
            .888..4444
            ..........";
        let rows: Vec<&str> = picture.split_whitespace().collect();
        let digits = rows.iter().flat_map(|row| row.chars());
        let sure: Vec<f32> = digits
            .map(|c| c.to_digit(10).unwrap_or(0) as f32 / 10.0)
            .collect();
        assert_eq!(blobs(&sure, 10), [Area::between((1, 1), (4, 3))]);
    }

    #[test]
    fn every_line_is_read_in_its_order() {
        let lines: Vec<_> = (1..=9).map(|width| RgbImage::new(width, 1)).collect();
        let read = each(&lines, |line| {
            Ok(Read {
                letters: vec![],
                confidence: line.width() as f32,
                steps: Steps::default(),
            })
        });
        let read: Vec<_> = read.unwrap().iter().map(|r| r.confidence as u32).collect();
        assert_eq!(read, (1..=9).collect::<Vec<_>>());
        assert!(each(&lines, |_| Err(failed("no"))).is_err());
    }

    /// A line with five letters of [`write`], which are 8 pixels apart.
    fn five_letters() -> RgbImage {
        let mut line = RgbImage::new(48, 16);
        write(&mut line, (4, 2), 12, 5);
        line
    }

    /// Each letter with the place of its middle.
    fn read_as(letters: &[(char, f32)]) -> Result<Read, Error> {
        let letters = letters.iter().map(|&(letter, at)| Letter { letter, at });
        Ok(Read {
            letters: letters.collect(),
            confidence: 1.0,
            steps: Steps::default(),
        })
    }

    fn text_of(read: Result<Read, Error>) -> String {
        read.unwrap().letters.iter().map(|l| l.letter).collect()
    }

    #[test]
    fn a_line_is_read_again_if_the_model_for_latin_leaves_ink_out() {
        let korean = |_: &RgbImage| read_as(&[('가', 11.0), ('U', 31.0), ('S', 39.0)]);
        let none = |_: &RgbImage| read_as(&[]);
        assert_eq!(text_of(latin_first(&five_letters(), none, korean)), "가US");
        let spaces = [
            (' ', 7.0),
            (' ', 15.0),
            (' ', 23.0),
            ('U', 31.0),
            ('S', 39.0),
        ];
        let some = |_: &RgbImage| read_as(&spaces);
        assert_eq!(text_of(latin_first(&five_letters(), some, korean)), "가US");
    }

    #[test]
    fn a_line_without_korean_keeps_what_the_model_for_latin_read() {
        let latin = |_: &RgbImage| read_as(&[('U', 31.0), ('S', 39.0)]);
        let korean = |_: &RgbImage| read_as(&[('V', 31.0), ('5', 39.0)]);
        assert_eq!(text_of(latin_first(&five_letters(), latin, korean)), "US");
    }

    #[test]
    fn a_line_is_read_once_if_every_letter_was_read() {
        let all = [
            ('a', 7.0),
            ('b', 15.0),
            ('c', 23.0),
            ('d', 31.0),
            ('e', 39.0),
        ];
        let latin = |_: &RgbImage| read_as(&all);
        let never = |_: &RgbImage| Err(failed("read twice"));
        assert_eq!(text_of(latin_first(&five_letters(), latin, never)), "abcde");
        let empty = RgbImage::new(48, 16);
        assert_eq!(text_of(latin_first(&empty, |_| read_as(&[]), never)), "");
    }

    #[test]
    fn a_missing_file_is_named() {
        let error = Models::open(Path::new("nowhere"), Script::Any)
            .err()
            .unwrap();
        assert!(
            matches!(&error, Error::Missing(p) if p.ends_with(FINDER.name)),
            "{error}"
        );
    }

    #[test]
    fn only_the_model_for_korean_is_needed_for_it() {
        let folder = std::env::temp_dir().join(format!("benchside-ocr-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        for file in [FINDER, KOREAN, KOREAN_LETTERS] {
            std::fs::write(folder.join(file.name), "").unwrap();
        }
        let missing = |script| Models::open(&folder, script).err().map(|e| e.to_string());
        let (korean, any) = (missing(Script::Korean), missing(Script::Any));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(korean, None);
        let latin = Error::Missing(folder.join(LATIN_LETTERS.name));
        assert_eq!(any, Some(latin.to_string()));
    }
}
