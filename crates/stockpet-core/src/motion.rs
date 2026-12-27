//! 캐릭터의 위치와 행동을 한 프레임씩 진행한다 (설계서 7장, 8장).
//!
//! 바깥 상황([`Env`])과 경과 시간을 받아 [`Behavior`]를 바꾸고 창의 왼쪽 위 좌표를
//! 계산한다. 좌표는 물리 픽셀, 속도 상수는 논리 픽셀이며 모니터 배율을 곱해 쓴다.
//! 고정 모드에서는 사용자가 끌 때만 좌표를 바꾸고, 걷기와 낙하는 제자리에서 진행한다.

use crate::behavior::{transition, Behavior, Event};
use crate::mood::Mood;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const GRAVITY: f64 = 2400.0; // 논리 픽셀/초²
/// 고정 모드에서 제자리 낙하 동작을 보여 주는 시간(초).
const FIXED_FALL: f64 = 0.6;
const THROW_WINDOW: Duration = Duration::from_millis(100);

type Point = (f64, f64);

/// 창의 왼쪽 위 모서리가 움직일 수 있는 범위.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    left: f64,
    right: f64,
    floor: f64,
}

impl Bounds {
    /// 모니터 작업 영역과 창 크기로 범위를 만든다. 창이 더 커도 범위가 뒤집히지 않는다.
    pub fn new(area_pos: Point, area_size: Point, window: Point) -> Self {
        Self {
            left: area_pos.0,
            right: (area_pos.0 + area_size.0 - window.0).max(area_pos.0),
            floor: area_pos.1 + area_size.1 - window.1,
        }
    }
}

/// 작업 영역 안에서 가로, 세로 백분율에 해당하는 창 위치. (0, 0)은 왼쪽 위, (100, 100)은
/// 오른쪽 아래에 창이 꼭 맞는 자리다.
pub fn percent_pos(area_pos: Point, area_size: Point, window: Point, percent: (u8, u8)) -> Point {
    let along = |pos: f64, area: f64, size: f64, p: u8| {
        pos + (area - size).max(0.0) * f64::from(p.min(100)) / 100.0
    };
    (
        along(area_pos.0, area_size.0, window.0, percent.0),
        along(area_pos.1, area_size.1, window.1, percent.1),
    )
}

/// 행동에 영향을 주는 바깥 상황.
#[derive(Clone, Copy, Debug)]
pub struct Env {
    pub mood: Mood,
    /// 장이 닫혀 있음. 연결 이상보다 우선한다.
    pub asleep: bool,
    /// 연결 이상.
    pub confused: bool,
    /// 동작 미리보기 중이라 걷기를 시작하지 않음.
    pub hold: bool,
}

/// 한 프레임의 입력.
pub struct Frame {
    pub now: Instant,
    /// 지난 프레임 이후 경과 시간(초).
    pub dt: f64,
    pub cursor: Point,
    pub bounds: Bounds,
    pub scale: f64,
    pub env: Env,
    /// 착지 동작의 길이(초). 그림이 없으면 0이고 착지를 건너뛴다.
    pub land_secs: f64,
}

pub struct Pet {
    behavior: Behavior,
    /// 처음 나타날 가로 위치. 0이면 화면 왼쪽 끝, 1이면 오른쪽 끝.
    start: f64,
    pos: Option<Point>,
    /// 1.0이면 오른쪽, -1.0이면 왼쪽.
    dir: f64,
    fixed: bool,
    last_mood: Mood,
    /// 다음 걷기까지 남은 시간. `None`이면 다음 프레임에 새로 뽑는다.
    wait: Option<f64>,
    walk_left: f64,
    /// 고정 모드에서 낙하 동작이 끝날 때까지 남은 시간.
    fall_left: f64,
    land_left: f64,
    velocity: Point,
    grab_offset: Option<Point>,
    trail: VecDeque<(Instant, Point)>,
}

impl Default for Pet {
    fn default() -> Self {
        Self {
            behavior: Behavior::Idle,
            start: 0.5,
            pos: None,
            dir: 1.0,
            fixed: false,
            last_mood: Mood::Calm,
            wait: None,
            walk_left: 0.0,
            fall_left: 0.0,
            land_left: 0.0,
            velocity: (0.0, 0.0),
            grab_offset: None,
            trail: VecDeque::new(),
        }
    }
}

impl Pet {
    /// 여러 캐릭터가 겹쳐 시작하지 않도록 `index`마다 다른 자리에서 시작한다. 0번은 가운데다.
    pub fn nth(index: usize) -> Self {
        Self {
            start: (0.5 + index as f64 * 0.38).fract(),
            ..Self::default()
        }
    }

    pub fn behavior(&self) -> Behavior {
        self.behavior
    }

    pub fn is_fixed(&self) -> bool {
        self.fixed
    }

    pub fn faces_left(&self) -> bool {
        self.dir < 0.0
    }

    /// 창을 초당 60회 옮겨야 하는 상태인지.
    pub fn is_moving(&self) -> bool {
        matches!(self.behavior, Behavior::Drag | Behavior::Fall)
            || (self.behavior == Behavior::Walk && !self.fixed)
    }

    pub fn start_drag(&mut self) {
        if self.apply(Event::Grab) {
            self.grab_offset = None;
            self.trail.clear();
        }
    }

    pub fn release(&mut self) {
        if self.apply(Event::Release) {
            self.velocity = throw_velocity(&self.trail);
            self.fall_left = FIXED_FALL;
        }
    }

    /// 고정 모드를 켜고 끈다. 끄면 그 자리에서 놓은 것처럼 바닥으로 떨어진다.
    pub fn set_fixed(&mut self, fixed: bool) {
        if self.fixed == fixed {
            return;
        }
        self.fixed = fixed;
        if fixed {
            self.behavior = Behavior::Idle;
        } else {
            self.start_drag();
            self.release();
        }
    }

    /// 고정 모드에서는 끌 때 말고는 창을 옮기지 않으므로 실제 위치를 받아 둔다.
    pub fn sync_pos(&mut self, pos: Point) {
        self.pos = Some(pos);
    }

    /// 한 프레임 진행하고 창의 새 위치를 돌려준다. `rand`는 0 이상 1 미만의 난수를 준다.
    pub fn step(&mut self, f: &Frame, rand: &mut dyn FnMut() -> f64) -> Point {
        let b = &f.bounds;
        let (mut x, mut y) = self
            .pos
            .unwrap_or((b.left + (b.right - b.left) * self.start, b.floor));
        if self.last_mood != f.env.mood {
            self.last_mood = f.env.mood;
            self.wait = None;
        }
        match self.behavior {
            Behavior::Idle => self.idle(f, x, rand),
            Behavior::Walk => {
                let step = f.env.mood.gait().map_or(0.0, |g| g.speed) * f.dt;
                self.walk_left -= step;
                if !self.fixed {
                    x += self.dir * step * f.scale;
                }
                let at_edge = !self.fixed && (x <= b.left || x >= b.right);
                if self.walk_left <= 0.0 || at_edge {
                    self.apply(Event::StopWalking);
                }
            }
            Behavior::Drag => {
                let off = *self
                    .grab_offset
                    .get_or_insert((f.cursor.0 - x, f.cursor.1 - y));
                (x, y) = (f.cursor.0 - off.0, f.cursor.1 - off.1);
                self.trail.push_back((f.now, (x, y)));
                while self
                    .trail
                    .front()
                    .is_some_and(|(t, _)| f.now.duration_since(*t) > THROW_WINDOW)
                {
                    self.trail.pop_front();
                }
            }
            Behavior::Fall => {
                let landed = if self.fixed {
                    self.fall_left -= f.dt;
                    self.fall_left <= 0.0
                } else {
                    self.velocity.1 += GRAVITY * f.scale * f.dt;
                    x += self.velocity.0 * f.dt;
                    y += self.velocity.1 * f.dt;
                    if x < b.left || x > b.right {
                        x = x.clamp(b.left, b.right);
                        self.velocity.0 *= -0.5;
                    }
                    y >= b.floor
                };
                if landed && self.apply(Event::HitFloor) {
                    self.land_left = f.land_secs;
                    if f.land_secs <= 0.0 {
                        self.apply(Event::LandDone);
                    }
                }
            }
            Behavior::Land => {
                self.land_left -= f.dt;
                if self.land_left <= 0.0 {
                    self.apply(Event::LandDone);
                }
            }
            Behavior::Sleep | Behavior::Confused => {}
        }
        self.follow_env(&f.env);
        if !self.fixed && !matches!(self.behavior, Behavior::Drag | Behavior::Fall) {
            // 모니터나 작업 표시줄이 바뀌어도 항상 바닥 위에 있게 한다.
            (x, y) = (x.clamp(b.left, b.right), b.floor);
        }
        self.pos = Some((x, y));
        (x, y)
    }

    fn idle(&mut self, f: &Frame, x: f64, rand: &mut dyn FnMut() -> f64) {
        let Some(gait) = f.env.mood.gait().filter(|_| !f.env.hold) else {
            return;
        };
        let mut pick = |(min, max): (f64, f64)| min + (max - min) * rand();
        let left = self.wait.unwrap_or_else(|| pick(gait.wait)) - f.dt;
        self.wait = Some(left);
        if left > 0.0 || !self.apply(Event::WalkTimer) {
            return;
        }
        self.wait = None;
        self.walk_left = gait.speed * pick(gait.walk);
        self.dir = if pick((0.0, 1.0)) < 0.5 { -1.0 } else { 1.0 };
        // 바로 앞이 화면 끝이면 반대쪽으로 걷는다.
        let room = if self.dir < 0.0 {
            x - f.bounds.left
        } else {
            f.bounds.right - x
        };
        if !self.fixed && room < self.walk_left * f.scale {
            self.dir = if x - f.bounds.left > f.bounds.right - x {
                -1.0
            } else {
                1.0
            };
        }
    }

    /// 장 운영, 연결, 기분에 맞춰 상태를 바꾼다. 여러 번 바뀌어도 한 프레임 안에 끝낸다.
    fn follow_env(&mut self, env: &Env) {
        let confused = env.confused && !env.asleep;
        loop {
            let event = match self.behavior {
                Behavior::Idle | Behavior::Walk if env.asleep => Event::MarketClosed,
                Behavior::Idle | Behavior::Walk if confused => Event::ConnectionLost,
                Behavior::Walk if env.hold || env.mood == Mood::Patient => Event::StopWalking,
                Behavior::Sleep if !env.asleep => Event::MarketOpened,
                Behavior::Confused if !confused => Event::ConnectionRestored,
                _ => return,
            };
            if !self.apply(event) {
                return;
            }
        }
    }

    fn apply(&mut self, event: Event) -> bool {
        match transition(self.behavior, event) {
            Some(next) => {
                self.behavior = next;
                true
            }
            None => false,
        }
    }
}

/// 마지막 0.1초의 이동량으로 던진 속도(물리 픽셀/초)를 구한다.
fn throw_velocity(trail: &VecDeque<(Instant, Point)>) -> Point {
    let (Some((t0, p0)), Some((t1, p1))) = (trail.front(), trail.back()) else {
        return (0.0, 0.0);
    };
    let secs = t1.duration_since(*t0).as_secs_f64();
    if secs <= 0.0 {
        return (0.0, 0.0);
    }
    ((p1.0 - p0.0) / secs, (p1.1 - p0.1) / secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAKE: Env = Env {
        mood: Mood::Calm,
        asleep: false,
        confused: false,
        hold: false,
    };

    fn frame(dt: f64, env: Env) -> Frame {
        Frame {
            now: Instant::now(),
            dt,
            cursor: (0.0, 0.0),
            bounds: Bounds::new((0.0, 0.0), (1128.0, 628.0), (128.0, 128.0)),
            scale: 1.0,
            env,
            land_secs: 0.0,
        }
    }

    fn at(behavior: Behavior, pos: Point) -> Pet {
        Pet {
            behavior,
            pos: Some(pos),
            ..Pet::default()
        }
    }

    fn step(pet: &mut Pet, f: &Frame) -> Point {
        pet.step(f, &mut || 0.9)
    }

    #[test]
    fn waits_walks_and_stops() {
        let mut pet = at(Behavior::Idle, (500.0, 500.0));
        step(&mut pet, &frame(20.0, AWAKE));
        assert_eq!(pet.behavior(), Behavior::Idle);
        step(&mut pet, &frame(20.0, AWAKE));
        assert_eq!(pet.behavior(), Behavior::Walk);
        assert_eq!(step(&mut pet, &frame(1.0, AWAKE)), (550.0, 500.0));
        step(&mut pet, &frame(10.0, AWAKE));
        assert_eq!(pet.behavior(), Behavior::Idle);
    }

    #[test]
    fn stops_at_screen_edge() {
        let mut pet = at(Behavior::Walk, (990.0, 500.0));
        pet.walk_left = 1000.0;
        assert_eq!(step(&mut pet, &frame(1.0, AWAKE)), (1000.0, 500.0));
        assert_eq!(pet.behavior(), Behavior::Idle);
    }

    #[test]
    fn patient_never_walks() {
        let patient = Env {
            mood: Mood::Patient,
            ..AWAKE
        };
        let mut pet = at(Behavior::Walk, (500.0, 500.0));
        pet.walk_left = 100.0;
        for _ in 0..100 {
            step(&mut pet, &frame(60.0, patient));
            assert_eq!(pet.behavior(), Behavior::Idle);
        }
    }

    #[test]
    fn drag_keeps_grab_offset_and_throws() {
        let mut pet = at(Behavior::Idle, (100.0, 100.0));
        let mut f = frame(0.0, AWAKE);
        pet.start_drag();
        f.cursor = (110.0, 120.0);
        step(&mut pet, &f);
        f.cursor = (160.0, 120.0);
        f.now += Duration::from_millis(50);
        assert_eq!(step(&mut pet, &f), (150.0, 100.0));
        pet.release();
        assert_eq!(pet.behavior(), Behavior::Fall);
        assert!((pet.velocity.0 - 1000.0).abs() < 1e-6 && pet.velocity.1 == 0.0);
    }

    #[test]
    fn landing_plays_or_is_skipped() {
        let mut pet = at(Behavior::Fall, (100.0, 0.0));
        assert_eq!(step(&mut pet, &frame(1.0, AWAKE)).1, 500.0);
        assert_eq!(pet.behavior(), Behavior::Idle);

        let mut pet = at(Behavior::Fall, (100.0, 0.0));
        let mut f = frame(1.0, AWAKE);
        f.land_secs = 1.5;
        step(&mut pet, &f);
        assert_eq!(pet.behavior(), Behavior::Land);
        step(&mut pet, &f);
        step(&mut pet, &f);
        assert_eq!(pet.behavior(), Behavior::Idle);
    }

    #[test]
    fn sleep_beats_confusion_and_returns_after_drag() {
        let env = Env {
            asleep: true,
            confused: true,
            ..AWAKE
        };
        let mut pet = at(Behavior::Confused, (100.0, 500.0));
        step(&mut pet, &frame(0.0, env));
        assert_eq!(pet.behavior(), Behavior::Sleep);
        pet.start_drag();
        assert_eq!(pet.behavior(), Behavior::Drag);
        step(&mut pet, &frame(0.0, env));
        pet.release();
        step(&mut pet, &frame(1.0, env));
        assert_eq!(pet.behavior(), Behavior::Sleep);
        step(&mut pet, &frame(0.0, AWAKE));
        assert_eq!(pet.behavior(), Behavior::Idle);
    }

    #[test]
    fn percent_position_stays_inside_the_area() {
        let at = |window, percent| percent_pos((10.0, 36.0), (800.0, 444.0), window, percent);
        assert_eq!(at((200.0, 200.0), (0, 0)), (10.0, 36.0));
        assert_eq!(at((200.0, 200.0), (50, 100)), (310.0, 280.0));
        assert_eq!(at((200.0, 200.0), (100, 100)), (610.0, 280.0));
        assert_eq!(at((900.0, 900.0), (100, 100)), (10.0, 36.0)); // 창이 더 큰 경우
    }

    #[test]
    fn fixed_mode_moves_only_when_dragged() {
        let mut pet = at(Behavior::Idle, (300.0, 200.0));
        pet.set_fixed(true);
        for _ in 0..50 {
            assert_eq!(step(&mut pet, &frame(1.0, AWAKE)), (300.0, 200.0));
        }
        pet.set_fixed(false);
        assert_eq!(pet.behavior(), Behavior::Fall);
    }

    /// 자는 중, 깨어 있을 때, 연결 이상일 때 모두 집힘 → 낙하 → 착지를 거쳐 원래 상태로
    /// 돌아간다. 돌아다닐 때는 바닥까지 떨어지고, 고정 모드에서는 놓은 자리에 남는다.
    #[test]
    fn every_state_is_grabbed_dropped_and_landed() {
        let asleep = Env {
            asleep: true,
            ..AWAKE
        };
        let confused = Env {
            confused: true,
            ..AWAKE
        };
        for fixed in [false, true] {
            for (from, env, rest) in [
                (Behavior::Sleep, asleep, Behavior::Sleep),
                (Behavior::Idle, AWAKE, Behavior::Idle),
                (Behavior::Walk, AWAKE, Behavior::Idle),
                (Behavior::Confused, confused, Behavior::Confused),
                (Behavior::Fall, asleep, Behavior::Sleep),
                (Behavior::Land, asleep, Behavior::Sleep),
            ] {
                let case = format!("{from:?} fixed={fixed}");
                let mut pet = at(from, (100.0, 500.0));
                pet.fixed = fixed;
                let mut f = frame(0.02, env);
                f.land_secs = 0.4;
                f.cursor = (110.0, 510.0);
                pet.start_drag();
                step(&mut pet, &f);
                f.cursor = (210.0, 210.0);
                assert_eq!(step(&mut pet, &f), (200.0, 200.0), "{case}");
                assert_eq!(pet.behavior(), Behavior::Drag, "{case}");
                pet.release();
                let mut seen = vec![pet.behavior()];
                let mut pos = (0.0, 0.0);
                for _ in 0..100 {
                    pos = step(&mut pet, &f);
                    if seen.last() != Some(&pet.behavior()) {
                        seen.push(pet.behavior());
                    }
                }
                assert_eq!(seen, [Behavior::Fall, Behavior::Land, rest], "{case}");
                assert_eq!(pos.1, if fixed { 200.0 } else { 500.0 }, "{case}");
            }
        }
    }
}
