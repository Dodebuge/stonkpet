//! Window motion for the M0 test: walk along the floor, follow the cursor while dragged,
//! fall with the throw velocity when released. All coordinates are physical pixels.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Character hit radius as a fraction of the window size. Must match RADIUS in src/pet.ts.
pub const HIT_RADIUS: f64 = 0.4;
const WALK_SPEED: f64 = 50.0; // logical px/s (Calm speed from design doc §7)
const GRAVITY: f64 = 2400.0; // logical px/s²
const THROW_WINDOW: Duration = Duration::from_millis(100);

/// Allowed range for the window's top-left corner.
pub struct Bounds {
    pub left: f64,
    pub right: f64,
    pub floor: f64,
}

enum Mode {
    Walk,
    Drag {
        offset: Option<(f64, f64)>,
        trail: VecDeque<(Instant, (f64, f64))>,
    },
    Fall {
        v: (f64, f64),
    },
}

pub struct Pet {
    pos: Option<(f64, f64)>,
    dir: f64,
    mode: Mode,
    /// Whether the window currently lets clicks pass through.
    pub ignoring: bool,
}

impl Pet {
    pub fn new() -> Self {
        Self {
            pos: None,
            dir: 1.0,
            mode: Mode::Walk,
            ignoring: false,
        }
    }

    pub fn is_dragging(&self) -> bool {
        matches!(self.mode, Mode::Drag { .. })
    }

    pub fn start_drag(&mut self) {
        self.mode = Mode::Drag {
            offset: None,
            trail: VecDeque::new(),
        };
    }

    pub fn release(&mut self) {
        if let Mode::Drag { trail, .. } = &self.mode {
            self.mode = Mode::Fall {
                v: throw_velocity(trail),
            };
        }
    }

    /// Advances one frame and returns the new window position.
    pub fn step(
        &mut self,
        now: Instant,
        dt: f64,
        cursor: (f64, f64),
        b: &Bounds,
        scale: f64,
    ) -> (f64, f64) {
        let (mut x, mut y) = self.pos.unwrap_or(((b.left + b.right) / 2.0, b.floor));
        let mut landed = false;
        match &mut self.mode {
            Mode::Walk => {
                x += self.dir * WALK_SPEED * scale * dt;
                if x <= b.left {
                    x = b.left;
                    self.dir = 1.0;
                } else if x >= b.right {
                    x = b.right;
                    self.dir = -1.0;
                }
                y = b.floor;
            }
            Mode::Drag { offset, trail } => {
                let off = *offset.get_or_insert((cursor.0 - x, cursor.1 - y));
                x = cursor.0 - off.0;
                y = cursor.1 - off.1;
                trail.push_back((now, (x, y)));
                while trail
                    .front()
                    .is_some_and(|(t, _)| now.duration_since(*t) > THROW_WINDOW)
                {
                    trail.pop_front();
                }
            }
            Mode::Fall { v } => {
                v.1 += GRAVITY * scale * dt;
                x += v.0 * dt;
                y += v.1 * dt;
                if x < b.left || x > b.right {
                    x = x.clamp(b.left, b.right);
                    v.0 = -v.0 * 0.5;
                }
                if y >= b.floor {
                    y = b.floor;
                    landed = true;
                }
            }
        }
        if landed {
            self.mode = Mode::Walk;
        }
        self.pos = Some((x, y));
        (x, y)
    }
}

fn throw_velocity(trail: &VecDeque<(Instant, (f64, f64))>) -> (f64, f64) {
    let (Some((t0, p0)), Some((t1, p1))) = (trail.front(), trail.back()) else {
        return (0.0, 0.0);
    };
    let secs = t1.duration_since(*t0).as_secs_f64();
    if secs <= 0.0 {
        return (0.0, 0.0);
    }
    ((p1.0 - p0.0) / secs, (p1.1 - p0.1) / secs)
}

/// `None` when the cursor is outside the window, otherwise whether it is over the character.
pub fn on_character(cursor: (f64, f64), pos: (f64, f64), size: f64) -> Option<bool> {
    let (lx, ly) = (cursor.0 - pos.0, cursor.1 - pos.1);
    if lx < 0.0 || ly < 0.0 || lx >= size || ly >= size {
        return None;
    }
    let (dx, dy) = (lx - size / 2.0, ly - size / 2.0);
    Some(dx * dx + dy * dy <= (size * HIT_RADIUS).powi(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Bounds = Bounds {
        left: 0.0,
        right: 1000.0,
        floor: 500.0,
    };

    #[test]
    fn walk_bounces_at_edges() {
        let mut pet = Pet::new();
        let now = Instant::now();
        pet.pos = Some((999.0, 500.0));
        assert_eq!(pet.step(now, 1.0, (0.0, 0.0), &B, 1.0), (1000.0, 500.0));
        assert_eq!(pet.dir, -1.0);
    }

    #[test]
    fn drag_keeps_grab_offset_and_throws() {
        let mut pet = Pet::new();
        let t = Instant::now();
        pet.pos = Some((100.0, 100.0));
        pet.start_drag();
        pet.step(t, 0.0, (110.0, 120.0), &B, 1.0);
        let p = pet.step(t + Duration::from_millis(50), 0.0, (160.0, 120.0), &B, 1.0);
        assert_eq!(p, (150.0, 100.0));
        pet.release();
        let Mode::Fall { v } = pet.mode else {
            panic!("expected fall")
        };
        assert!((v.0 - 1000.0).abs() < 1e-6 && v.1 == 0.0);
    }

    #[test]
    fn fall_lands_and_walks() {
        let mut pet = Pet::new();
        pet.pos = Some((100.0, 0.0));
        pet.mode = Mode::Fall { v: (0.0, 0.0) };
        let p = pet.step(Instant::now(), 1.0, (0.0, 0.0), &B, 1.0);
        assert_eq!(p.1, 500.0);
        assert!(matches!(pet.mode, Mode::Walk));
    }

    #[test]
    fn hit_test() {
        assert_eq!(on_character((64.0, 64.0), (0.0, 0.0), 128.0), Some(true));
        assert_eq!(on_character((2.0, 2.0), (0.0, 0.0), 128.0), Some(false));
        assert_eq!(on_character((200.0, 2.0), (0.0, 0.0), 128.0), None);
    }
}
