//! The motion of program status marks: working dots that light in turn, and the hop of a
//! mark waiting on the user. One clock drives every mark at a capped rate, and slower in a
//! window in the background, so a mark doesn't redraw the window on every display frame.
use super::Workspace;
use gpui::{App, Context, Task};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// One cycle of the working dots: each lights in turn, then all rest for a beat.
const WORKING_DOTS_PERIOD: Duration = Duration::from_millis(1200);
/// How often a program waiting on the user hops.
const ATTENTION_HOP_PERIOD: Duration = Duration::from_millis(2400);
/// The part of each hop cycle the mark is off the ground.
const HOP: f32 = 0.12;
/// Time between frames while a mark moves in the focused window, and in one in the background.
const ACTIVE_FRAME: Duration = Duration::from_millis(33);
const BACKGROUND_FRAME: Duration = Duration::from_millis(100);

/// Which moving marks a frame drew.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Drawn {
    dots: bool,
    hop: bool,
}

/// Where the status marks are in their motion for one frame. Marks stand still when motion
/// is off.
#[derive(Clone)]
pub struct StatusMotion {
    elapsed: Option<Duration>,
    drawn: Rc<Cell<Drawn>>,
}

impl StatusMotion {
    pub fn still() -> Self {
        Self {
            elapsed: None,
            drawn: Rc::default(),
        }
    }

    pub fn moving(&self) -> bool {
        self.elapsed.is_some()
    }

    /// The opacity of working dot `index` now; none while marks stand still.
    pub fn dot_opacity(&self, index: usize) -> Option<f32> {
        let t = phase(self.elapsed?, WORKING_DOTS_PERIOD);
        self.drawn.set(Drawn {
            dots: true,
            ..self.drawn.get()
        });
        Some(working_dot_opacity(index, t))
    }

    /// How far a waiting mark is off the ground now, in pixels; none while marks stand still.
    pub fn hop(&self) -> Option<f32> {
        let t = phase(self.elapsed?, ATTENTION_HOP_PERIOD);
        self.drawn.set(Drawn {
            hop: true,
            ..self.drawn.get()
        });
        Some(attention_hop(t))
    }
}

/// The clock behind every status mark in a window.
pub struct StatusClock {
    epoch: Instant,
    drawn: Rc<Cell<Drawn>>,
    ticking: Option<Task<()>>,
}

impl Default for StatusClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            drawn: Rc::default(),
            ticking: None,
        }
    }
}

fn frame(active: bool) -> Duration {
    if active {
        ACTIVE_FRAME
    } else {
        BACKGROUND_FRAME
    }
}

impl StatusClock {
    /// How far into the hop cycle the clock is at `now`.
    fn time_in_hop(&self, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.epoch);
        Duration::from_secs_f32(
            phase(elapsed, ATTENTION_HOP_PERIOD) * ATTENTION_HOP_PERIOD.as_secs_f32(),
        )
    }

    /// Whether the marks drawn last look different at `now`. A hop that ended within the
    /// last frame still needs one to come down.
    fn needs_frame(&self, drawn: Drawn, active: bool, now: Instant) -> bool {
        drawn.dots
            || (drawn.hop
                && self.time_in_hop(now) < ATTENTION_HOP_PERIOD.mul_f32(HOP) + frame(active))
    }

    /// How long until the marks drawn last need another frame.
    fn next_frame_in(&self, drawn: Drawn, active: bool, now: Instant) -> Duration {
        if self.needs_frame(drawn, active, now) {
            return frame(active);
        }
        // Between hops nothing moves, so sleep until the next one starts.
        ATTENTION_HOP_PERIOD.saturating_sub(self.time_in_hop(now))
    }
}

impl Workspace {
    /// The status marks' motion for this frame: still when Animation style is Off, the
    /// desktop asks for less motion, or the window is in the background and Animate status
    /// in background windows is off.
    pub(super) fn status_motion(&self, cx: &App) -> StatusMotion {
        let interface = &self.settings.interface;
        let moving = interface.animation.duration().is_some()
            && !cx.reduce_motion()
            && (self.window_active || interface.animate_status_in_background);
        StatusMotion {
            elapsed: moving.then(|| self.status_clock.epoch.elapsed()),
            drawn: self.status_clock.drawn.clone(),
        }
    }

    /// Keep drawing frames while the last frame drew a moving mark. The clock stops by
    /// itself once a frame draws none, and the next render starts it again.
    pub(super) fn keep_status_moving(&mut self, cx: &mut Context<Self>) {
        if self.status_clock.ticking.is_some() {
            return;
        }
        let first = frame(self.window_active);
        self.status_clock.ticking = Some(cx.spawn(async move |this, cx| {
            let mut delay = first;
            loop {
                cx.background_executor().timer(delay).await;
                let next = this.update(cx, |ws, cx| {
                    let clock = &ws.status_clock;
                    let drawn = clock.drawn.get();
                    if drawn == Drawn::default() {
                        ws.status_clock.ticking = None;
                        return None;
                    }
                    let now = Instant::now();
                    // The next frame records what it draws; until then the marks stay put.
                    if clock.needs_frame(drawn, ws.window_active, now) {
                        clock.drawn.take();
                        cx.notify();
                    }
                    Some(clock.next_frame_in(drawn, ws.window_active, now))
                });
                match next {
                    Ok(Some(next)) => delay = next,
                    _ => break,
                }
            }
        }));
    }
}

/// How far through a cycle of `period` the clock is at `elapsed`, from 0 to 1.
fn phase(elapsed: Duration, period: Duration) -> f32 {
    (elapsed.as_secs_f64() % period.as_secs_f64() / period.as_secs_f64()) as f32
}

/// Dot `index`'s opacity at `t` through the cycle: a highlight sweeps left to right over
/// the first three quarters, and the last quarter is dim.
fn working_dot_opacity(index: usize, t: f32) -> f32 {
    let distance = (t * 4. - (index as f32 + 0.5)).abs();
    0.3 + 0.65 * (1. - distance).clamp(0., 1.)
}

/// A waiting mark's lift at `t` through its cycle: one quick hop, then rest.
fn attention_hop(t: f32) -> f32 {
    if t >= HOP {
        return 0.;
    }
    3. * (std::f32::consts::PI * t / HOP).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_dots_light_in_turn_then_rest() {
        let brightest = |t: f32| {
            (0..3)
                .max_by(|a, b| working_dot_opacity(*a, t).total_cmp(&working_dot_opacity(*b, t)))
                .unwrap()
        };
        assert_eq!([0.125, 0.375, 0.625].map(brightest), [0, 1, 2]);
        assert!((0..3).all(|i| working_dot_opacity(i, 0.95) < 0.35));
        assert!((working_dot_opacity(1, 0.375) - 0.95).abs() < 1e-5);
    }

    #[test]
    fn waiting_marks_hop_once_per_cycle() {
        assert_eq!(attention_hop(0.), 0.);
        assert!((attention_hop(0.06) - 3.).abs() < 1e-4);
        assert_eq!(attention_hop(0.5), 0.);
    }

    #[test]
    fn dots_draw_at_a_capped_rate_and_slower_in_the_background() {
        let clock = StatusClock::default();
        let dots = Drawn {
            dots: true,
            hop: false,
        };
        let now = clock.epoch + Duration::from_millis(700);
        assert_eq!(clock.next_frame_in(dots, true, now), ACTIVE_FRAME);
        assert_eq!(clock.next_frame_in(dots, false, now), BACKGROUND_FRAME);
    }

    #[test]
    fn a_hop_sleeps_between_hops() {
        let clock = StatusClock::default();
        let hop = Drawn {
            dots: false,
            hop: true,
        };
        let mid_hop = clock.epoch + Duration::from_millis(100);
        assert_eq!(clock.next_frame_in(hop, true, mid_hop), ACTIVE_FRAME);
        let landing = clock.epoch + Duration::from_millis(300);
        assert!(clock.needs_frame(hop, true, landing), "it comes down");
        let resting = clock.epoch + Duration::from_millis(1400);
        let wait = clock.next_frame_in(hop, true, resting);
        assert!((wait.as_secs_f32() - 1.0).abs() < 1e-3, "{wait:?}");
    }

    #[test]
    fn still_marks_record_nothing() {
        let still = StatusMotion::still();
        assert_eq!(still.dot_opacity(0), None);
        assert_eq!(still.hop(), None);
        assert_eq!(still.drawn.get(), Drawn::default());
    }
}
