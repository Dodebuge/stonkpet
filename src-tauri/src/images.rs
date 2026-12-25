//! 사용자가 지정한 PNG 폴더와 GIF를 읽어 재생할 프레임으로 만든다 (설계서 4장).
//!
//! 이미지는 Rust가 읽고 검증한 뒤 앱 전용 URI 스킴으로 웹뷰에 넘긴다. 주소에는 파일 경로
//! 대신 `세대-묶음-프레임` 번호만 쓴다. 이미지 묶음마다 클릭 통과 판정에 쓸 저해상도
//! 마스크를 만들고, 그림이 없는 동작은 [`CharacterSet::resolve`]에서 대체한다.

use crate::settings::{Character, ClipKey, Common};
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, ImageFormat, ImageReader, RgbaImage};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use stockpet_core::behavior::Behavior;
use stockpet_core::dream::Dream;
use stockpet_core::mood::Mood;

const MAX_FRAMES: usize = 60;
const MAX_SIDE: u32 = 1024;
const DEFAULT_FPS: u32 = 8;
/// 재생 시간이 0인 GIF 프레임에 쓰는 값. 브라우저의 관례를 따른다.
const GIF_FALLBACK_MS: u32 = 100;
const MASK_SIDE: usize = 64;
const MASK_ALPHA: u8 = 32;

/// 내장 임시 그림의 반지름(창 크기 대비). `src/builtin.ts`의 RADIUS와 같아야 한다.
const BUILTIN_RADIUS: f64 = 0.4;

/// 불투명한 영역 표시. 모든 프레임을 합친 결과다.
struct Mask(Vec<bool>);

impl Mask {
    fn new() -> Self {
        Self(vec![false; MASK_SIDE * MASK_SIDE])
    }

    /// 화면과 같은 배치(정사각형 창의 아래쪽 가운데에 맞춤)로 표시한다.
    fn add(&mut self, image: &RgbaImage) {
        let (w, h) = image.dimensions();
        let side = w.max(h);
        let (dx, dy) = ((side - w) / 2, side - h);
        let cell = |v: u32| (v as usize * MASK_SIDE) / side as usize;
        for (x, y, pixel) in image.enumerate_pixels() {
            if pixel.0[3] >= MASK_ALPHA {
                self.0[cell(y + dy) * MASK_SIDE + cell(x + dx)] = true;
            }
        }
    }

    /// `x`, `y`는 창 크기 대비 0 이상 1 미만.
    fn hit(&self, x: f64, y: f64) -> bool {
        let cell = |v: f64| ((v * MASK_SIDE as f64) as usize).min(MASK_SIDE - 1);
        self.0[cell(y) * MASK_SIDE + cell(x)]
    }
}

/// 같은 경로에서 읽은 프레임 묶음.
struct Frames {
    pngs: Vec<Vec<u8>>,
    /// GIF에 든 프레임별 재생 시간.
    delays: Option<Vec<u32>>,
    mask: Mask,
}

/// 동작 하나. 여러 동작이 같은 `frames`를 가리킬 수 있다.
struct Clip {
    frames: usize,
    fps: Option<u32>,
}

/// 캐릭터 하나의 이미지 전체.
#[derive(Default)]
pub struct CharacterSet {
    generation: u64,
    frames: Vec<Frames>,
    clips: BTreeMap<ClipKey, Clip>,
}

/// 지금 상황에서 보여 줄 그림.
pub struct Resolved {
    /// `None`이면 내장 임시 그림.
    pub key: Option<ClipKey>,
    /// 대기 그림을 흔들며 이동한다.
    pub bob: bool,
    /// 내장 꿈 풍선을 겹쳐 표시한다.
    pub balloon: bool,
}

/// 설정 화면에 보여 줄 동작별 결과.
pub struct Report {
    pub key: ClipKey,
    /// 성공하면 장수.
    pub result: Result<usize, String>,
}

/// 상대 경로와 `~`를 풀 때 기준이 되는 폴더.
pub struct Dirs {
    pub home: PathBuf,
    pub settings: PathBuf,
}

impl Dirs {
    fn expand(&self, text: &str, relative_to: &Path) -> PathBuf {
        let text = text.trim();
        if text == "~" {
            return self.home.clone();
        }
        match text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
            Some(rest) => self.home.join(rest),
            None => relative_to.join(text), // 절대 경로면 join이 그대로 돌려준다
        }
    }
}

impl CharacterSet {
    /// 캐릭터의 모든 동작을 읽는다. 실패한 동작은 빼고, 이유는 결과 목록에 담는다.
    pub fn load(character: &Character, dirs: &Dirs, generation: u64) -> (Self, Vec<Report>) {
        let base = dirs.expand(&character.base_path, &dirs.settings);
        let mut set = Self {
            generation,
            ..Self::default()
        };
        let mut loaded: HashMap<PathBuf, Result<usize, String>> = HashMap::new();
        let mut reports = Vec::new();
        for (key, config) in character.clips() {
            let path = dirs.expand(&config.path, &base);
            let result = loaded.entry(path).or_insert_with_key(|path| {
                load_frames(path).map(|frames| {
                    set.frames.push(frames);
                    set.frames.len() - 1
                })
            });
            if let Ok(frames) = result {
                let fps = config.fps;
                set.clips.insert(
                    key,
                    Clip {
                        frames: *frames,
                        fps,
                    },
                );
            }
            let result = result.clone().map(|i| set.frames[i].pngs.len());
            reports.push(Report { key, result });
        }
        (set, reports)
    }

    /// 그림이 없을 때의 대체 순서 (설계서 4.3).
    pub fn resolve(&self, behavior: Behavior, mood: Mood, dream: Dream) -> Resolved {
        let have = |key: ClipKey| self.clips.contains_key(&key).then_some(key);
        let calm = || have(ClipKey::Idle(Mood::Calm));
        let idle = || have(ClipKey::Idle(mood)).or_else(calm);
        let (key, bob, balloon) = match behavior {
            Behavior::Idle => (idle(), false, false),
            Behavior::Walk => match have(ClipKey::Walk(mood)) {
                Some(key) => (Some(key), false, false),
                None => (idle(), true, false),
            },
            Behavior::Sleep => match have(ClipKey::Sleep(dream)) {
                Some(key) => (Some(key), false, false),
                None => {
                    let key = have(ClipKey::Sleep(Dream::Plain)).or_else(calm);
                    (key, false, dream != Dream::Plain)
                }
            },
            Behavior::Drag | Behavior::Fall | Behavior::Land | Behavior::Confused => {
                let common = Common::from_behavior(behavior).map(ClipKey::Common);
                (common.and_then(have).or_else(calm), false, false)
            }
        };
        Resolved { key, bob, balloon }
    }

    /// 동작의 프레임 번호와 재생 시간(밀리초).
    pub fn playback(&self, key: ClipKey) -> Option<(Vec<String>, Vec<u32>)> {
        let clip = self.clips.get(&key)?;
        let frames = &self.frames[clip.frames];
        let ids = (0..frames.pngs.len())
            .map(|i| format!("{}-{}-{i}", self.generation, clip.frames))
            .collect();
        let delays = match (clip.fps, &frames.delays) {
            (None, Some(delays)) => delays.clone(),
            (fps, _) => vec![1000 / fps.unwrap_or(DEFAULT_FPS).max(1); frames.pngs.len()],
        };
        Some((ids, delays))
    }

    /// 착지 그림의 길이(초). 없으면 0이고 착지를 건너뛴다.
    pub fn land_secs(&self) -> f64 {
        self.playback(ClipKey::Common(Common::Land))
            .map_or(0.0, |(_, delays)| {
                f64::from(delays.iter().sum::<u32>()) / 1000.0
            })
    }

    /// 창 안의 위치가 캐릭터 위인지. `x`, `y`는 창 크기 대비 0 이상 1 미만.
    pub fn hit(&self, key: Option<ClipKey>, x: f64, y: f64, flip: bool) -> bool {
        match key.and_then(|k| self.clips.get(&k)) {
            Some(clip) => {
                let x = if flip { 1.0 - x } else { x };
                self.frames[clip.frames].mask.hit(x, y)
            }
            None => (x - 0.5).hypot(y - 0.5) <= BUILTIN_RADIUS,
        }
    }

    /// [`CharacterSet::playback`]이 준 번호로 PNG를 찾는다.
    pub fn png(&self, id: &str) -> Option<&[u8]> {
        let mut parts = id.split('-');
        let mut next = || parts.next()?.parse::<u64>().ok();
        if next()? != self.generation {
            return None;
        }
        let frames = self.frames.get(usize::try_from(next()?).ok()?)?;
        let png = frames.pngs.get(usize::try_from(next()?).ok()?)?;
        Some(png)
    }
}

fn load_frames(path: &Path) -> Result<Frames, String> {
    if path.is_dir() {
        load_png_dir(path)
    } else if !path.exists() {
        Err("경로를 찾을 수 없습니다".into())
    } else if has_extension(path, "gif") {
        load_gif(path)
    } else {
        Err("PNG 폴더나 GIF 파일을 지정하세요".into())
    }
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn load_png_dir(dir: &Path) -> Result<Frames, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("폴더를 열 수 없습니다: {e}"))?;
    let mut files: Vec<(Vec<Part>, PathBuf)> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| has_extension(p, "png") && p.is_file())
        .map(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            (natural_key(&name), p.clone())
        })
        .collect();
    files.sort();
    match files.len() {
        0 => return Err("폴더에 PNG가 없습니다".into()),
        n if n > MAX_FRAMES => return Err(format!("{n}장입니다. 최대 {MAX_FRAMES}장")),
        _ => {}
    }
    let mut frames = Frames {
        pngs: Vec::new(),
        delays: None,
        mask: Mask::new(),
    };
    for (_, path) in files {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let bytes = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
        check_size(&bytes, ImageFormat::Png).map_err(|e| format!("{name}: {e}"))?;
        let image = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
            .map_err(|_| format!("{name}: 깨진 이미지입니다"))?;
        frames.mask.add(&image.into_rgba8());
        frames.pngs.push(bytes);
    }
    Ok(frames)
}

/// GIF를 완성된 프레임으로 풀어 PNG로 바꾼다.
fn load_gif(path: &Path) -> Result<Frames, String> {
    let broken = |_| "깨진 GIF입니다".to_string();
    let bytes = std::fs::read(path).map_err(|e| format!("파일을 열 수 없습니다: {e}"))?;
    check_size(&bytes, ImageFormat::Gif)?;
    let decoder = GifDecoder::new(BufReader::new(Cursor::new(&bytes))).map_err(broken)?;
    let mut frames = Frames {
        pngs: Vec::new(),
        delays: None,
        mask: Mask::new(),
    };
    let mut delays = Vec::new();
    for frame in decoder.into_frames() {
        let frame = frame.map_err(broken)?;
        if frames.pngs.len() == MAX_FRAMES {
            return Err(format!("프레임이 최대 {MAX_FRAMES}장을 넘습니다"));
        }
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = num / den.max(1);
        delays.push(if ms == 0 { GIF_FALLBACK_MS } else { ms });
        let image = frame.into_buffer();
        frames.mask.add(&image);
        let mut png = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(broken)?;
        frames.pngs.push(png);
    }
    if frames.pngs.is_empty() {
        return Err("GIF에 프레임이 없습니다".into());
    }
    frames.delays = Some(delays);
    Ok(frames)
}

/// 픽셀을 풀기 전에 크기부터 확인한다.
fn check_size(bytes: &[u8], format: ImageFormat) -> Result<(), String> {
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| "깨진 이미지입니다".to_string())?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("{w}×{h}입니다. 한 변은 최대 {MAX_SIDE}픽셀"));
    }
    Ok(())
}

/// 자연 정렬용 조각. 숫자는 앞의 0을 뺀 자릿수, 값 순서로 비교한다.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(usize, String),
    Text(String),
}

/// `2.png`가 `10.png`보다 먼저 오게 하는 정렬 키.
fn natural_key(name: &str) -> Vec<Part> {
    let lower = name.to_lowercase();
    lower
        .as_bytes()
        .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
        .map(|chunk| {
            let text = String::from_utf8_lossy(chunk);
            if chunk[0].is_ascii_digit() {
                let digits = text.trim_start_matches('0');
                Part::Number(digits.len(), digits.into())
            } else {
                Part::Text(text.into())
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{test_dir, ClipConfig, Settings};
    use image::Rgba;

    fn write_png(path: &Path, w: u32, h: u32, color: [u8; 4]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        RgbaImage::from_pixel(w, h, Rgba(color)).save(path).unwrap();
    }

    fn clip(path: &str) -> ClipConfig {
        ClipConfig {
            path: path.into(),
            fps: None,
        }
    }

    fn character(base: &str) -> Character {
        let mut c = Settings::default().characters.remove("my-pet").unwrap();
        c.base_path = base.into();
        c
    }

    #[test]
    fn natural_order() {
        let mut names = ["a10.png", "a2.png", "A1.png", "a02b.png", "b.png"];
        names.sort_by_key(|n| natural_key(n));
        assert_eq!(names, ["A1.png", "a2.png", "a02b.png", "a10.png", "b.png"]);
    }

    #[test]
    fn paths() {
        let dirs = Dirs {
            home: "/home/me".into(),
            settings: "/cfg".into(),
        };
        let base = Path::new("/base");
        assert_eq!(dirs.expand("~/a/b", base), Path::new("/home/me/a/b"));
        assert_eq!(dirs.expand("a/b", base), Path::new("/base/a/b"));
        assert_eq!(dirs.expand("/a/b", base), Path::new("/a/b"));
    }

    #[test]
    fn loads_shares_and_reports_errors() {
        let dir = test_dir("images");
        let red = [255, 0, 0, 255];
        for name in ["1.png", "2.png", "10.png"] {
            write_png(&dir.join("base/calm").join(name), 8, 8, red);
        }
        write_png(&dir.join("base/huge/1.png"), MAX_SIDE + 1, 1, red);
        for i in 0..=MAX_FRAMES {
            write_png(&dir.join(format!("base/many/{i}.png")), 1, 1, red);
        }
        std::fs::create_dir_all(dir.join("base/empty")).unwrap();
        std::fs::create_dir_all(dir.join("base/broken")).unwrap();
        std::fs::write(dir.join("base/broken/1.png"), b"not a png").unwrap();

        // basePath가 상대 경로면 설정 폴더 기준이다.
        let mut c = character("base");
        c.idle.insert(Mood::Calm, clip("calm"));
        c.idle.insert(Mood::Joy, clip("calm"));
        c.idle.insert(Mood::Gloomy, clip("missing"));
        c.idle.insert(Mood::Scream, clip("huge"));
        c.idle.insert(Mood::Frenzy, clip("many"));
        c.idle.insert(Mood::Patient, clip("empty"));
        c.idle.insert(Mood::Healthy, clip("broken"));
        let dirs = Dirs {
            home: dir.clone(),
            settings: dir.clone(),
        };
        let (set, reports) = CharacterSet::load(&c, &dirs, 7);
        let ok: Vec<_> = reports.iter().filter(|r| r.result.is_ok()).collect();
        assert_eq!(ok.len(), 2);
        assert_eq!(reports.len(), 7);
        assert_eq!(set.frames.len(), 1, "같은 경로는 한 번만 올린다");

        let (ids, delays) = set.playback(ClipKey::Idle(Mood::Joy)).unwrap();
        assert_eq!(ids, ["7-0-0", "7-0-1", "7-0-2"]);
        assert_eq!(delays, [125; 3]);
        assert!(set.png("7-0-2").is_some());
        for bad in ["6-0-0", "7-0-3", "7-1-0", "7-0", "x", "../../x"] {
            assert!(set.png(bad).is_none());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 두 번째 프레임이 왼쪽 위 1픽셀만 바꿔도 나머지는 첫 프레임 그대로여야 한다.
    #[test]
    fn partial_gif_frames_are_composited() {
        let dir = test_dir("gif");
        let path = dir.join("a.gif");
        let palette = [255, 0, 0, 0, 0, 255];
        let mut enc =
            gif::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 2, &palette).unwrap();
        enc.write_frame(&gif::Frame {
            width: 2,
            height: 2,
            buffer: vec![0; 4].into(),
            delay: 5,
            ..Default::default()
        })
        .unwrap();
        enc.write_frame(&gif::Frame {
            width: 1,
            height: 1,
            buffer: vec![1].into(),
            ..Default::default()
        })
        .unwrap();
        drop(enc);

        let frames = load_frames(&path).unwrap();
        assert_eq!(frames.delays, Some(vec![50, GIF_FALLBACK_MS]));
        let second = image::load_from_memory(&frames.pngs[1])
            .unwrap()
            .into_rgba8();
        assert_eq!(second.dimensions(), (2, 2));
        assert_eq!(second.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(second.get_pixel(1, 1).0, [255, 0, 0, 255]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mask_matches_bottom_centred_layout() {
        // 위쪽 절반만 불투명한 가로 2:1 그림은 창의 세로 50~75%에 놓인다.
        let image = RgbaImage::from_fn(200, 100, |x, y| {
            Rgba([0, 0, 0, if y < 50 && x < 100 { 255 } else { 0 }])
        });
        let mut mask = Mask::new();
        mask.add(&image);
        assert!(!mask.hit(0.2, 0.4));
        assert!(mask.hit(0.2, 0.6));
        assert!(!mask.hit(0.8, 0.6));
        assert!(!mask.hit(0.2, 0.9));
    }

    #[test]
    fn fallback_order() {
        let set = |keys: &[ClipKey]| CharacterSet {
            clips: keys
                .iter()
                .map(|k| {
                    (
                        *k,
                        Clip {
                            frames: 0,
                            fps: None,
                        },
                    )
                })
                .collect(),
            ..CharacterSet::default()
        };
        let calm = ClipKey::Idle(Mood::Calm);
        let joy = ClipKey::Idle(Mood::Joy);
        let walk = ClipKey::Walk(Mood::Joy);
        let plain = ClipKey::Sleep(Dream::Plain);
        let get = |s: &CharacterSet, b, d| {
            let r = s.resolve(b, Mood::Joy, d);
            (r.key, r.bob, r.balloon)
        };
        let all = set(&[calm, joy, walk, plain]);
        assert_eq!(
            get(&all, Behavior::Walk, Dream::Plain),
            (Some(walk), false, false)
        );
        assert_eq!(
            get(&all, Behavior::Sleep, Dream::Happy),
            (Some(plain), false, true)
        );
        assert_eq!(
            get(&all, Behavior::Drag, Dream::Plain),
            (Some(calm), false, false)
        );
        let some = set(&[calm, joy]);
        assert_eq!(
            get(&some, Behavior::Walk, Dream::Plain),
            (Some(joy), true, false)
        );
        assert_eq!(
            get(&set(&[calm]), Behavior::Idle, Dream::Plain),
            (Some(calm), false, false)
        );
        let none = CharacterSet::default();
        assert_eq!(
            get(&none, Behavior::Sleep, Dream::Nightmare),
            (None, false, true)
        );
        assert!(none.hit(None, 0.5, 0.5, false) && !none.hit(None, 0.05, 0.05, false));
    }
}
