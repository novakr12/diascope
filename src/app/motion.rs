use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Motion {
    length: Duration,
    start: Option<Instant>,
    time: f32,
}

impl Motion {
    pub fn new(milliseconds: u64) -> Self {
        Self {
            length: Duration::from_millis(milliseconds),
            start: None,
            time: 0.0,
        }
    }

    pub fn tick(&mut self, now: Instant) {
        let start = *self.start.get_or_insert(now);
        let passed = now.saturating_duration_since(start);
        self.time = passed.div_duration_f32(self.length).min(1.0);
    }

    pub fn is_over(&self) -> bool {
        self.time >= 1.0
    }

    pub fn share(&self) -> f32 {
        1.0 - (1.0 - self.time).powi(3)
    }
}

pub fn between(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_same_time_at_every_refresh_rate() {
        for hertz in [30, 60, 75, 120, 144, 165, 240, 360] {
            let frame = Duration::from_secs(1) / hertz;
            let first = Instant::now();
            let mut motion = Motion::new(200);
            let mut shares = Vec::new();
            for number in 0.. {
                motion.tick(first + frame * number);
                shares.push(motion.share());
                if motion.is_over() {
                    break;
                }
            }
            let time = frame * (shares.len() as u32 - 1);
            assert!(time >= Duration::from_millis(199), "{hertz} Hz");
            assert!(time < Duration::from_millis(201) + frame, "{hertz} Hz");
            assert_eq!((shares[0], shares[shares.len() - 1]), (0.0, 1.0));
            assert!(shares.is_sorted());
        }
    }
}
