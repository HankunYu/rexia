//! Inertial scrolling: after fingers leave a touchpad, scrolling coasts on at the speed
//! they left with and slows down, the way GTK and macOS scroll. Its tuning matches
//! GPUI's touchscreen flings, the `UIScrollView` model.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How much speed is left after each millisecond of coasting.
const DECAY_PER_MS: f32 = 0.998;
/// Slower than this, in pixels per second, a fling doesn't start or comes to rest.
const MIN_SPEED: f32 = 50.;
const STOP_SPEED: f32 = 10.;
const MAX_SPEED: f32 = 8000.;
/// The release speed comes from this much of the end of the scroll.
const WINDOW: Duration = Duration::from_millis(100);
/// Touchpads report every 5 to 15 ms while fingers move; a longer gap means they rested.
const STOPPED_GAP: Duration = Duration::from_millis(40);

#[derive(Default)]
pub struct Momentum {
    /// Recent scrolls, in pixels, while fingers are down.
    samples: VecDeque<(Instant, f32)>,
    fling: Option<Fling>,
}

struct Fling {
    /// Pixels per second, signed like scroll deltas.
    velocity: f32,
    started: Instant,
    /// How far the fling has scrolled so far.
    travelled: f32,
}

impl Momentum {
    /// Fingers scrolled by `delta` pixels: any fling stops, and the scroll counts
    /// toward the next one.
    pub fn track(&mut self, delta: f32, now: Instant) {
        self.fling = None;
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > WINDOW)
        {
            self.samples.pop_front();
        }
        self.samples.push_back((now, delta));
    }

    /// Fingers lifted: coast on if they were still moving fast enough. True if it does.
    pub fn release(&mut self, now: Instant) -> bool {
        let velocity = self.velocity(now);
        self.samples.clear();
        if velocity.abs() < MIN_SPEED {
            return false;
        }
        self.fling = Some(Fling {
            velocity: velocity.clamp(-MAX_SPEED, MAX_SPEED),
            started: now,
            travelled: 0.,
        });
        true
    }

    pub fn stop(&mut self) {
        self.samples.clear();
        self.fling = None;
    }

    pub fn coasting(&self) -> bool {
        self.fling.is_some()
    }

    /// The pixels to scroll since the last step, or none once the fling has stopped.
    pub fn step(&mut self, now: Instant) -> Option<f32> {
        let fling = self.fling.as_mut()?;
        let duration = (STOP_SPEED / fling.velocity.abs()).ln() / DECAY_PER_MS.ln();
        let ms = (now.duration_since(fling.started).as_secs_f32() * 1000.).min(duration);
        // The distance is the integral of v₀·kᵗ, with v₀ in pixels per millisecond.
        let distance = fling.velocity / 1000. * (DECAY_PER_MS.powf(ms) - 1.) / DECAY_PER_MS.ln();
        let delta = distance - fling.travelled;
        fling.travelled = distance;
        if ms >= duration {
            self.fling = None;
        }
        Some(delta)
    }

    /// The speed over the last stretch of continuous movement, in pixels per second.
    fn velocity(&self, now: Instant) -> f32 {
        let Some(&(last, _)) = self.samples.back() else {
            return 0.;
        };
        if now.duration_since(last) > STOPPED_GAP {
            return 0.;
        }
        // Walk back through the movement since fingers last rested. Time runs from its
        // oldest sample, so that sample's delta, which happened before then, doesn't count.
        let mut first = last;
        let mut distance = 0.;
        let mut pending = 0.;
        for &(at, delta) in self.samples.iter().rev() {
            if first.duration_since(at) > STOPPED_GAP {
                break;
            }
            distance += pending;
            pending = delta;
            first = at;
        }
        let seconds = last.duration_since(first).as_secs_f32();
        if seconds <= 0. {
            return 0.;
        }
        distance / seconds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_quick_scroll_coasts_on_and_slows_to_a_stop() {
        let start = Instant::now();
        let mut momentum = Momentum::default();
        for i in 0..6 {
            momentum.track(-20., at(start, i * 10));
        }
        assert!(momentum.release(at(start, 55)));
        let first = momentum.step(at(start, 71)).unwrap();
        assert!(first < 0., "coasts the way fingers moved");
        let later = momentum.step(at(start, 87)).unwrap();
        assert!(later < 0. && later.abs() < first.abs(), "slows down");
        let mut total = first + later;
        // Long after the fling has run its course, which takes about 2.6 s.
        while let Some(delta) = momentum.step(at(start, 10_000)) {
            total += delta;
        }
        assert!(!momentum.coasting());
        // 2000 px/s, decaying 0.2% a millisecond, coasts about 1000 px.
        assert!((-1100. ..-900.).contains(&total), "{total}");
    }

    #[test]
    fn resting_fingers_or_slow_scrolls_dont_coast() {
        let start = Instant::now();
        let mut momentum = Momentum::default();
        momentum.track(-20., at(start, 0));
        momentum.track(-20., at(start, 10));
        assert!(
            !momentum.release(at(start, 200)),
            "fingers rested before lifting"
        );
        momentum.track(-0.2, at(start, 300));
        momentum.track(-0.2, at(start, 310));
        assert!(!momentum.release(at(start, 315)), "too slow");
    }

    #[test]
    fn scrolling_again_stops_a_fling() {
        let start = Instant::now();
        let mut momentum = Momentum::default();
        momentum.track(30., at(start, 0));
        momentum.track(30., at(start, 10));
        assert!(momentum.release(at(start, 12)));
        momentum.track(1., at(start, 30));
        assert!(!momentum.coasting());
        assert_eq!(momentum.step(at(start, 40)), None);
    }
}
