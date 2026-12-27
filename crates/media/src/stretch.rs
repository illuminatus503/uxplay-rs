//! Makes a stream of samples follow its times without breaks: small differences by making a
//! piece a little longer or shorter, and short holes by filling them with an echo that fades.

const CHANNELS: usize = 2;
const RATE: u64 = 44_100;
const SECOND: u64 = 1_000_000_000;
/// Largest change of the length of a piece: 1/50. More than what `Margin` needs.
const MAX_CHANGE: usize = 50;
/// Largest hole that is filled, in samples: two packets of AAC-ELD, 24 ms.
const MAX_HOLE: usize = 1060;
/// Samples in which the sound comes back after a hole.
const FADE: usize = 128;

type Sample = [f32; CHANNELS];

#[derive(Default)]
pub struct Stretch {
    /// When the current run without breaks began, and its samples until now.
    run: Option<(u64, u64)>,
    /// The end of what was played.
    tail: Vec<Sample>,
}

/// A piece of sound with its new time.
#[derive(Debug, PartialEq)]
pub struct Piece {
    pub time: u64,
    pub samples: Vec<Sample>,
    /// Whether it does not follow the previous one.
    pub jump: bool,
}

fn duration(samples: u64) -> u64 {
    u64::try_from(u128::from(samples) * u128::from(SECOND) / u128::from(RATE)).unwrap_or(0)
}

impl Stretch {
    pub fn piece(&mut self, time: u64, samples: Vec<Sample>) -> Piece {
        let len = samples.len();
        let piece = self.run.and_then(|(start, count)| {
            let end = start.saturating_add(duration(count));
            let late = time >= end;
            let hole = time
                .abs_diff(end)
                .saturating_mul(RATE)
                .saturating_add(SECOND / 2)
                / SECOND;
            let hole = usize::try_from(hole).ok()?;
            let samples = if hole == 0 {
                samples.clone()
            } else if hole <= len / MAX_CHANGE {
                resample(&samples, if late { len + hole } else { len - hole })
            } else if late && hole <= MAX_HOLE.min(self.tail.len()) {
                self.fill(hole, &samples)
            } else {
                return None;
            };
            Some(Piece {
                time: end,
                samples,
                jump: false,
            })
        });
        let piece = piece.unwrap_or(Piece {
            time,
            samples,
            jump: true,
        });
        let new = piece.samples.len() as u64;
        self.run = match self.run {
            Some((start, count)) if !piece.jump => Some((start, count + new)),
            _ => Some((piece.time, new)),
        };
        if piece.jump {
            self.tail.clear();
        }
        self.tail.extend_from_slice(&piece.samples);
        let old = self.tail.len().saturating_sub(MAX_HOLE);
        self.tail.drain(..old);
        piece
    }

    /// The last sound backwards, which joins it without a step, ever more quiet.
    fn fill(&self, hole: usize, samples: &[Sample]) -> Vec<Sample> {
        let echo = self.tail.iter().rev().take(hole).enumerate();
        let echo = echo.map(|(n, sample)| sample.map(|s| s * (1.0 - n as f32 / hole as f32)));
        let back = samples.iter().enumerate();
        let back = back.map(|(n, sample)| sample.map(|s| s * (n as f32 / FADE as f32).min(1.0)));
        echo.chain(back).collect()
    }
}

/// Changes the number of samples, with cubic interpolation.
fn resample(samples: &[Sample], len: usize) -> Vec<Sample> {
    let step = samples.len() as f64 / len.max(1) as f64;
    let at = |n: usize| {
        samples
            .get(n)
            .or(samples.last())
            .copied()
            .unwrap_or_default()
    };
    (0..len)
        .map(|n| {
            let place = n as f64 * step;
            let index = place as usize;
            let t = (place - index as f64) as f32;
            let [a, b, c, d] = [index.saturating_sub(1), index, index + 1, index + 2].map(at);
            std::array::from_fn(|channel| {
                let of = |sample: Sample| sample.get(channel).copied().unwrap_or_default();
                let (a, b, c, d) = (of(a), of(b), of(c), of(d));
                let slope = (c - a) * 0.5;
                let square = a - 2.5 * b + 2.0 * c - 0.5 * d;
                let cube = 1.5 * (b - c) + 0.5 * (d - a);
                ((cube * t + square) * t + slope) * t + b
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(from: usize, len: usize) -> Vec<Sample> {
        (from..from + len)
            .map(|n| [(n as f32 * 0.05).sin(), (n as f32 * 0.05).cos()])
            .collect()
    }

    fn largest_step(samples: &[Sample]) -> f32 {
        let steps = samples.windows(2).map(|w| (w[1][0] - w[0][0]).abs());
        steps.fold(0.0, f32::max)
    }

    /// Two samples less in each piece, for a long time: the times are kept, and there is no click.
    #[test]
    fn follows_the_times() {
        for change in [-2_i64, 0, 2] {
            let mut stretch = Stretch::default();
            let mut all = Vec::new();
            for n in 0..500_u64 {
                let samples = n.cast_signed() * (480 + change);
                let time = SECOND + duration(samples.cast_unsigned());
                let piece = stretch.piece(time, tone(n as usize * 480, 480));
                assert_eq!(piece.jump, n == 0);
                assert!(piece.time.abs_diff(time) < 60_000, "{n}");
                all.extend(piece.samples);
            }
            assert!(all.len().abs_diff((500 * (480 + change)) as usize) <= 2);
            assert!(largest_step(&all) < 0.056, "{}", largest_step(&all));
        }
    }

    #[test]
    fn fills_short_holes() {
        let mut stretch = Stretch::default();
        let first = stretch.piece(0, tone(0, 960));
        let second = stretch.piece(duration(1440), tone(1440, 480));
        assert!(!second.jump);
        assert_eq!(second.samples.len(), 960);
        let all = [first.samples, second.samples].concat();
        assert!(largest_step(&all) < 0.06, "{}", largest_step(&all));
        // Longer ones are silence, and what comes from before is not mixed.
        assert!(stretch.piece(duration(10_000), tone(0, 480)).jump);
        assert!(stretch.piece(duration(9_000), tone(0, 480)).jump);
    }
}
