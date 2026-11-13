//! 最近 100 ms 和 30 ms 的响度。

use std::collections::VecDeque;

const RMS_MS: u32 = 100;
const FAST_MS: u32 = 30;

pub struct Meter {
    hops: VecDeque<(f32, u32)>,
    frames: u32,
    rate: u32,
    channels: u16,
}

impl Meter {
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            hops: VecDeque::new(),
            frames: 0,
            rate,
            channels: channels.max(1),
        }
    }

    /// 推入一块交错 f32，返回 (约 100 ms RMS, 约 30 ms RMS)。
    pub fn push(&mut self, pcm: &[f32]) -> (f32, f32) {
        let channels = usize::from(self.channels);
        let frames = (pcm.len() / channels) as u32;
        let energy: f32 = pcm.iter().map(|sample| sample * sample).sum();
        self.hops.push_back((energy, pcm.len() as u32));
        self.frames = self.frames.saturating_add(frames);

        let max = self.rate * RMS_MS / 1000;
        while self.frames > max && self.hops.len() > 1 {
            if let Some((_, count)) = self.hops.pop_front() {
                self.frames = self.frames.saturating_sub(count / self.channels as u32);
            }
        }

        let rms = mix(self.hops.iter().copied());
        let want = self.rate * FAST_MS / 1000;
        let mut acc = 0u32;
        let mut sum = 0.0f32;
        let mut count = 0u32;
        for &(energy, samples) in self.hops.iter().rev() {
            sum += energy;
            count += samples;
            acc = acc.saturating_add(samples / self.channels as u32);
            if acc >= want {
                break;
            }
        }
        let fast = if count == 0 {
            0.0
        } else {
            (sum / count as f32).sqrt()
        };
        (rms, fast)
    }
}

fn mix(hops: impl Iterator<Item = (f32, u32)>) -> f32 {
    let mut sum = 0.0f32;
    let mut n = 0u32;
    for (energy, count) in hops {
        sum += energy;
        n += count;
    }
    if n == 0 { 0.0 } else { (sum / n as f32).sqrt() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_zero() {
        let mut meter = Meter::new(48_000, 2);
        assert_eq!(meter.push(&vec![0.0; 480]), (0.0, 0.0));
    }

    #[test]
    fn windows_are_measured_in_frames() {
        let mut meter = Meter::new(48_000, 2);
        let loud = vec![0.5; 480]; // 5 ms
        for _ in 0..30 {
            meter.push(&loud);
        }
        let quiet = vec![0.0; 480];
        for _ in 0..6 {
            meter.push(&quiet);
        }
        let (rms, fast) = meter.push(&quiet);
        // 100 ms 窗口还留有声音，30 ms 快窗口已经掉下去。
        assert!(rms > 0.3, "{rms}");
        assert!(fast < 0.01, "{fast}");
    }
}
