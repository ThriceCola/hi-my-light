//! WASAPI 回环：录默认扬声器正在播放的声音，不是麦克风。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::follow::{BeatCtl, BeatFollow};
use super::meter::Meter;
use super::{Error, Sample, TICK};

mod wasapi;

use wasapi::{Com, Session};

pub const SUPPORTED: bool = true;

const CHECK_DEVICE: Duration = Duration::from_secs(2);
const HOP: Duration = Duration::from_millis(5);
/// 引擎空闲时不再给回环包；等这么久还没新包就按静音推进时间轴。
const IDLE_SILENCE: Duration = Duration::from_millis(50);

pub struct Capture {
    stop: Arc<AtomicBool>,
    dead: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Sample>>>,
    beat: Arc<BeatCtl>,
    error: Arc<Mutex<Option<String>>>,
}

impl Capture {
    pub fn start() -> Result<Self, Error> {
        let stop = Arc::new(AtomicBool::new(false));
        let dead = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        let beat = BeatCtl::new();
        let error = Arc::new(Mutex::new(None));
        let flag = stop.clone();
        let died = dead.clone();
        let slot = latest.clone();
        let beats = beat.clone();
        let fault = error.clone();
        thread::Builder::new()
            .name("hi-my-light-audio".into())
            .spawn(move || {
                if let Err(err) = run(flag, slot, beats) {
                    *fault.lock().expect("audio error") = Some(err.to_string());
                }
                died.store(true, Ordering::Relaxed);
            })
            .map_err(|err| Error::Backend(err.to_string()))?;
        Ok(Self {
            stop,
            dead,
            latest,
            beat,
            error,
        })
    }

    pub fn set_beat(&self, on: bool) {
        self.beat.set_on(on);
    }

    pub fn beat_ready(&self) -> bool {
        self.beat.ready()
    }

    pub fn beat_error(&self) -> Option<String> {
        self.beat.error()
    }

    pub fn clear_beat(&self, seq: u64) {
        let mut slot = self.latest.lock().expect("audio slot");
        if let Some(sample) = slot.as_mut()
            && sample.seq == seq
        {
            sample.downbeat = false;
            sample.beat = false;
        }
    }

    pub fn reset_beat(&self) {
        self.beat.request_reset();
    }

    pub fn try_sample(&self) -> Result<Option<Sample>, Error> {
        if self.dead.load(Ordering::Relaxed) {
            let detail = self.error.lock().expect("audio error").clone();
            return Err(match detail {
                Some(detail) => Error::Backend(detail),
                None => Error::Backend("音频线程已退出".into()),
            });
        }
        Ok(*self.latest.lock().expect("audio slot"))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Sample>>>,
    beat: Arc<BeatCtl>,
) -> Result<(), Error> {
    let _com = Com::init()?;
    let enumerator = wasapi::enumerator()?;
    let mut session = Session::open(&enumerator)?;
    let mut meter = Meter::new(session.rate(), session.channels());
    let mut follow = BeatFollow::new(Arc::clone(&beat), session.rate(), session.channels());
    let mut pcm = Vec::new();
    let mut silence = Vec::new();
    let mut seq = 0u64;
    let mut last_packet = Instant::now();
    let mut checked = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        if checked.elapsed() >= CHECK_DEVICE {
            checked = Instant::now();
            if wasapi::default_device_id(&enumerator).is_ok_and(|id| id != session.device_id())
                && let Ok(next) = Session::open(&enumerator)
            {
                session = next;
                meter = Meter::new(session.rate(), session.channels());
                follow = BeatFollow::new(Arc::clone(&beat), session.rate(), session.channels());
                last_packet = Instant::now();
            }
        }

        let mut heard = false;
        let drained = session.drain(&mut pcm, |data, discontinuity| {
            heard = true;
            publish(
                data,
                discontinuity,
                &mut meter,
                &mut follow,
                &latest,
                &beat,
                &mut seq,
            );
        });

        match drained {
            Ok(_) => {
                if heard {
                    last_packet = Instant::now();
                } else if last_packet.elapsed() >= IDLE_SILENCE {
                    let frames =
                        (u64::from(session.rate()) * HOP.as_millis() as u64 / 1000) as usize;
                    let channels = usize::from(session.channels());
                    silence.clear();
                    silence.resize(frames * channels, 0.0);
                    publish(
                        &silence,
                        false,
                        &mut meter,
                        &mut follow,
                        &latest,
                        &beat,
                        &mut seq,
                    );
                }
            }
            Err(_) => {
                follow.stall();
                store(&latest, Sample::default(), false);
                match Session::open(&enumerator) {
                    Ok(next) => {
                        session = next;
                        meter = Meter::new(session.rate(), session.channels());
                        follow =
                            BeatFollow::new(Arc::clone(&beat), session.rate(), session.channels());
                        last_packet = Instant::now();
                    }
                    Err(_) => thread::sleep(TICK),
                }
                continue;
            }
        }

        session.wait(HOP);
    }
    Ok(())
}

fn publish(
    pcm: &[f32],
    discontinuity: bool,
    meter: &mut Meter,
    follow: &mut BeatFollow,
    latest: &Mutex<Option<Sample>>,
    beat: &BeatCtl,
    seq: &mut u64,
) {
    if discontinuity {
        follow.stall();
    }
    let (rms, rms_fast) = meter.push(pcm);
    let (_fast, downbeat, beat_hit, beat_lag_ms) = follow.feed(pcm);
    *seq = seq.wrapping_add(1);
    let latch = beat.on.load(Ordering::Relaxed);
    store(
        latest,
        Sample {
            rms,
            loud: false,
            seq: *seq,
            rms_fast,
            downbeat,
            beat: beat_hit,
            beat_lag_ms,
        },
        latch,
    );
}

fn store(latest: &Mutex<Option<Sample>>, sample: Sample, latch: bool) {
    let mut slot = latest.lock().expect("audio slot");
    let (downbeat, beat) = if latch {
        (
            sample.downbeat || slot.as_ref().is_some_and(|prev| prev.downbeat),
            sample.beat || slot.as_ref().is_some_and(|prev| prev.beat),
        )
    } else {
        (false, false)
    };
    *slot = Some(Sample {
        downbeat,
        beat,
        ..sample
    });
}

#[cfg(test)]
mod live {
    use super::*;
    use std::time::Duration;

    #[test]
    #[ignore = "需要系统正在播放声音"]
    fn capture_hears_playback() {
        let cap = Capture::start().expect("capture");
        let mut max = 0.0f32;
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(80));
            match cap.try_sample() {
                Ok(Some(sample)) => max = max.max(sample.rms),
                Ok(None) => {}
                Err(err) => panic!("capture failed: {err}"),
            }
        }
        assert!(max > 0.01, "capture rms={max:.5}; loopback should have PCM");
    }

    #[test]
    #[ignore = "会加载 BeatNet 模型，需要几秒"]
    fn beat_model_loads() {
        let cap = Capture::start().expect("capture");
        cap.set_beat(true);
        let mut error = None;
        for _ in 0..200 {
            thread::sleep(Duration::from_millis(80));
            error = cap.beat_error();
            if cap.beat_ready() {
                return;
            }
            if error.is_some() {
                break;
            }
            let _ = cap.try_sample();
        }
        panic!("beat model not ready: {error:?}");
    }
}
