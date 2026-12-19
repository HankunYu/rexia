//! The motion of program status marks: working dots that light in turn, and the hop of a
//! mark waiting on the user. Every mark redraws the whole window, so one clock drives them
//! all with as few frames as the motion needs: the dots step four times a cycle, a hop draws
//! a handful of frames, and a frame the window draws anyway counts for both.
use super::Workspace;
use gpui::{App, Context, Task};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// One cycle of the working dots: each lights in turn, then all rest for a beat. A window in
/// the background steps them half as often.
const WORKING_DOTS_PERIOD: Duration = Duration::from_millis(1200);
const BACKGROUND_DOTS_PERIOD: Duration = Duration::from_millis(2400);
const DOT_STEPS: u32 = 4;
/// How often a program waiting on the user hops.
const ATTENTION_HOP_PERIOD: Duration = Duration::from_millis(2400);
/// The part of each hop cycle the mark is off the ground.
const HOP: f32 = 0.12;
/// Time between frames during a hop in the focused window, and in one in the background.
const ACTIVE_HOP_FRAME: Duration = Duration::from_millis(50);
const BACKGROUND_HOP_FRAME: Duration = Duration::from_millis(100);
/// How long a dot step waits for a frame the window draws anyway before drawing its own:
/// longer in the background, where terminals redraw three times a second.
const ACTIVE_SHARE: Duration = Duration::from_millis(100);
const BACKGROUND_SHARE: Duration = Duration::from_millis(333);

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
    active: bool,
    drawn: Rc<Cell<Drawn>>,
}

impl StatusMotion {
    pub fn still() -> Self {
        Self {
            elapsed: None,
            active: true,
            drawn: Rc::default(),
        }
    }

    pub fn moving(&self) -> bool {
        self.elapsed.is_some()
    }

    /// The opacity of working dot `index` now; none while marks stand still.
    pub fn dot_opacity(&self, index: usize) -> Option<f32> {
        let step = dot_step(self.elapsed?, self.active) % DOT_STEPS;
        self.drawn.set(Drawn {
            dots: true,
            ..self.drawn.get()
        });
        let middle = (step as f32 + 0.5) / DOT_STEPS as f32;
        Some(working_dot_opacity(index, middle))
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

/// The moving marks a part of the window drew last, and when, since the clock's epoch.
/// The sidebar is its own part: it can replay a frame the rest of the window draws anew.
#[derive(Default)]
struct Region {
    drawn: Rc<Cell<Drawn>>,
    rendered: Cell<Duration>,
}

impl Region {
    fn start(&self, now: Duration) {
        self.rendered.set(now);
        self.drawn.take();
    }
}

/// The clock behind every status mark in a window.
pub struct StatusClock {
    epoch: Instant,
    window: Region,
    sidebar: Region,
    ticking: Option<Task<()>>,
}

impl Default for StatusClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            window: Region::default(),
            sidebar: Region::default(),
            ticking: None,
        }
    }
}

fn hop_frame(active: bool) -> Duration {
    if active {
        ACTIVE_HOP_FRAME
    } else {
        BACKGROUND_HOP_FRAME
    }
}

fn dot_length(active: bool) -> Duration {
    let period = if active {
        WORKING_DOTS_PERIOD
    } else {
        BACKGROUND_DOTS_PERIOD
    };
    period / DOT_STEPS
}

fn dot_step(elapsed: Duration, active: bool) -> u32 {
    (elapsed.as_nanos() / dot_length(active).as_nanos()) as u32
}

/// Whether a hop is in the air at `elapsed`.
fn hopping(elapsed: Duration) -> bool {
    phase(elapsed, ATTENTION_HOP_PERIOD) < HOP
}

impl StatusClock {
    /// The sidebar draws anew: its marks record themselves again.
    pub fn start_sidebar_frame(&self) {
        self.sidebar.start(self.epoch.elapsed());
    }

    /// Whether the sidebar's marks look different now than when it last drew.
    pub fn sidebar_due(&self, active: bool) -> bool {
        Self::needs_frame(
            self.sidebar.drawn.get(),
            self.sidebar.rendered.get(),
            self.epoch.elapsed(),
            active,
        )
    }

    /// Whether either part's marks look different now, and when to look again.
    fn check(&self, active: bool) -> Option<(bool, Duration)> {
        let now = self.epoch.elapsed();
        let regions = [&self.window, &self.sidebar].map(|r| (r.drawn.get(), r.rendered.get()));
        if regions.iter().all(|(drawn, _)| *drawn == Drawn::default()) {
            return None;
        }
        let needs = regions
            .iter()
            .any(|&(drawn, rendered)| Self::needs_frame(drawn, rendered, now, active));
        let next = regions
            .iter()
            .filter(|(drawn, _)| *drawn != Drawn::default())
            .map(|&(drawn, _)| Self::next_tick(drawn, now, active))
            .min()
            .unwrap_or(Duration::MAX);
        Some((needs, next))
    }

    /// Whether marks drawn at `rendered` look different at `now`.
    fn needs_frame(drawn: Drawn, rendered: Duration, now: Duration, active: bool) -> bool {
        (drawn.dots && dot_step(now, active) != dot_step(rendered, active))
            || (drawn.hop && (hopping(now) || hopping(rendered)))
    }

    /// How long from `now` until the marks drawn need looking at again.
    fn next_tick(drawn: Drawn, now: Duration, active: bool) -> Duration {
        let mut next = Duration::MAX;
        if drawn.dots {
            let boundary = dot_length(active) * (dot_step(now, active) + 1);
            let share = if active {
                ACTIVE_SHARE
            } else {
                BACKGROUND_SHARE
            };
            next = next.min(boundary - now + share);
        }
        if drawn.hop {
            next = next.min(if hopping(now) {
                hop_frame(active)
            } else {
                let into = Duration::from_secs_f64(
                    phase(now, ATTENTION_HOP_PERIOD) as f64 * ATTENTION_HOP_PERIOD.as_secs_f64(),
                );
                ATTENTION_HOP_PERIOD.saturating_sub(into)
            });
        }
        next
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
        let clock = &self.status_clock;
        let region = if self.sidebar_bounds.drawing.get() {
            &clock.sidebar
        } else {
            &clock.window
        };
        StatusMotion {
            elapsed: moving.then(|| region.rendered.get()),
            active: self.window_active,
            drawn: region.drawn.clone(),
        }
    }

    /// Note a new frame, whose moving marks record themselves as they're drawn, and keep the
    /// clock going while there are moving marks. It stops by itself once neither the window
    /// nor the sidebar draws any.
    pub(super) fn keep_status_moving(&mut self, cx: &mut Context<Self>) {
        let clock = &mut self.status_clock;
        clock.window.start(clock.epoch.elapsed());
        if clock.ticking.is_some() {
            return;
        }
        let first = hop_frame(self.window_active);
        self.status_clock.ticking = Some(cx.spawn(async move |this, cx| {
            let mut delay = first;
            loop {
                cx.background_executor().timer(delay).await;
                let next = this.update(cx, |ws, cx| {
                    let Some((needs, next)) = ws.status_clock.check(ws.window_active) else {
                        ws.status_clock.ticking = None;
                        return None;
                    };
                    // Drawing the sidebar reads the workspace, so it draws again too.
                    if needs {
                        cx.notify();
                    }
                    Some(next)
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

    const DOTS: Drawn = Drawn {
        dots: true,
        hop: false,
    };
    const HOPS: Drawn = Drawn {
        dots: false,
        hop: true,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn working_dots_light_in_turn_then_rest() {
        let motion = |at| StatusMotion {
            elapsed: Some(ms(at)),
            active: true,
            drawn: Rc::default(),
        };
        let lit = |at| {
            let motion = motion(at);
            (0..3)
                .map(|i| motion.dot_opacity(i).unwrap())
                .collect::<Vec<_>>()
        };
        for (at, bright) in [(0, Some(0)), (310, Some(1)), (650, Some(2)), (1000, None)] {
            let opacities = lit(at);
            for (i, opacity) in opacities.iter().enumerate() {
                let expected = if Some(i) == bright { 0.95 } else { 0.3 };
                assert!((opacity - expected).abs() < 1e-5, "{at} ms: {opacities:?}");
            }
        }
    }

    #[test]
    fn waiting_marks_hop_once_per_cycle() {
        assert_eq!(attention_hop(0.), 0.);
        assert!((attention_hop(0.06) - 3.).abs() < 1e-4);
        assert_eq!(attention_hop(0.5), 0.);
    }

    #[test]
    fn dots_draw_once_a_step_and_share_frames() {
        // Within a step nothing changes; past its end a frame is due.
        assert!(!StatusClock::needs_frame(DOTS, ms(10), ms(290), true));
        assert!(StatusClock::needs_frame(DOTS, ms(290), ms(310), true));
        // A frame drawn for other reasons after the step began already shows it.
        assert!(!StatusClock::needs_frame(DOTS, ms(320), ms(350), true));
        // The next step begins at 300 ms; it waits a little longer for a shared frame in
        // the background.
        assert_eq!(StatusClock::next_tick(DOTS, ms(100), true), ms(300));
        // The background steps every 600 ms.
        assert!(!StatusClock::needs_frame(DOTS, ms(290), ms(310), false));
        assert_eq!(StatusClock::next_tick(DOTS, ms(100), false), ms(833));
    }

    #[test]
    fn a_hop_draws_a_few_frames_then_sleeps_until_the_next() {
        assert!(StatusClock::needs_frame(HOPS, ms(50), ms(100), true));
        assert_eq!(
            StatusClock::next_tick(HOPS, ms(100), true),
            ACTIVE_HOP_FRAME
        );
        assert_eq!(
            StatusClock::next_tick(HOPS, ms(100), false),
            BACKGROUND_HOP_FRAME
        );
        // It comes down after the hop, then rests.
        assert!(StatusClock::needs_frame(HOPS, ms(250), ms(320), true));
        assert!(!StatusClock::needs_frame(HOPS, ms(320), ms(1400), true));
        let wait = StatusClock::next_tick(HOPS, ms(1400), true);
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
