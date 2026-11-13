//! WASAPI 回环会话：只在这个模块里碰 COM。

use std::ffi::c_void;
use std::ptr::null_mut;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{GUID, IUnknown, PCWSTR};

use super::super::Error;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// 音频线程上的 COM 生命周期。
pub struct Com;

impl Com {
    pub fn init() -> Result<Self, Error> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|err| Error::Backend(format!("初始化 COM: {err}")))?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn enumerator() -> Result<IMMDeviceEnumerator, Error> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None::<&IUnknown>, CLSCTX_ALL) }
            .map_err(|err| Error::Backend(format!("创建音频设备枚举器: {err}")))?;
    Ok(enumerator)
}

pub fn default_device_id(enumerator: &IMMDeviceEnumerator) -> Result<String, Error> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|err| Error::Backend(format!("没有默认扬声器: {err}")))?;
    device_id(&device)
}

fn device_id(device: &IMMDevice) -> Result<String, Error> {
    let id =
        unsafe { device.GetId() }.map_err(|err| Error::Backend(format!("读取扬声器 ID: {err}")))?;
    let text =
        unsafe { id.to_string() }.map_err(|_| Error::Backend("扬声器 ID 不是 UTF-16".into()));
    unsafe { CoTaskMemFree(Some(id.0 as *const c_void)) };
    text
}

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub struct Session {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    format: Format,
    device_id: String,
    event: Option<Event>,
}

impl Session {
    pub fn open(enumerator: &IMMDeviceEnumerator) -> Result<Self, Error> {
        // Windows 10 1703 起支持事件驱动的回环；更老的系统退回轮询。
        match Self::open_ex(enumerator, true) {
            Ok(session) => Ok(session),
            Err(_) => Self::open_ex(enumerator, false),
        }
    }

    fn open_ex(enumerator: &IMMDeviceEnumerator, evented: bool) -> Result<Self, Error> {
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|err| Error::Backend(format!("没有默认扬声器: {err}")))?;
        let device_id = device_id(&device)?;
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|err| Error::Backend(format!("打开默认扬声器: {err}")))?;

        let raw = unsafe { client.GetMixFormat() }
            .map_err(|err| Error::Backend(format!("读取扬声器格式: {err}")))?;
        let format = match unsafe { Format::from_mix(raw) } {
            Ok(format) => format,
            Err(err) => {
                unsafe { CoTaskMemFree(Some(raw as *const c_void)) };
                return Err(err);
            }
        };
        let event = if evented {
            let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
                .map_err(|err| Error::Backend(format!("创建回环事件: {err}")))?;
            Some(Event(handle))
        } else {
            None
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | if evented {
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            } else {
                0
            };
        let started =
            unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, raw, None) };
        unsafe { CoTaskMemFree(Some(raw as *const c_void)) };
        started.map_err(|err| Error::Backend(format!("启动扬声器回环: {err}")))?;

        if let Some(event) = event.as_ref() {
            unsafe { client.SetEventHandle(event.0) }
                .map_err(|err| Error::Backend(format!("绑定回环事件: {err}")))?;
        }

        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|err| Error::Backend(format!("打开回环采集: {err}")))?;
        unsafe { client.Start() }.map_err(|err| Error::Backend(format!("开始回环采集: {err}")))?;

        Ok(Self {
            client,
            capture,
            format,
            device_id,
            event,
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn rate(&self) -> u32 {
        self.format.rate
    }

    pub fn channels(&self) -> u16 {
        self.format.channels
    }

    /// 取走当前所有回环包。回调里的 bool 表示包之间有断点。
    pub fn drain(
        &mut self,
        pcm: &mut Vec<f32>,
        mut on_pcm: impl FnMut(&[f32], bool),
    ) -> Result<bool, Error> {
        let mut any = false;
        loop {
            let frames = unsafe { self.capture.GetNextPacketSize() }
                .map_err(|err| Error::Backend(format!("读取回环包: {err}")))?;
            if frames == 0 {
                break;
            }

            let mut data: *mut u8 = null_mut();
            let mut got = 0u32;
            let mut flags = 0u32;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut got, &mut flags, None, None)
            }
            .map_err(|err| Error::Backend(format!("读取回环缓冲: {err}")))?;

            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            if silent || data.is_null() {
                pcm.clear();
                pcm.resize(got as usize * usize::from(self.format.channels), 0.0);
            } else {
                let bytes = got as usize * usize::from(self.format.block_align);
                let bytes = unsafe { std::slice::from_raw_parts(data, bytes) };
                self.format.decode(bytes, pcm);
            }

            let discontinuity = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            unsafe { self.capture.ReleaseBuffer(got) }
                .map_err(|err| Error::Backend(format!("归还回环缓冲: {err}")))?;
            on_pcm(pcm, discontinuity);
            any = true;
        }
        Ok(any)
    }

    /// 有事件时等新包，没有事件时退回定时轮询。
    pub fn wait(&self, timeout: Duration) {
        if let Some(event) = self.event.as_ref() {
            let millis = timeout.as_millis().min(u128::from(u32::MAX)) as u32;
            unsafe {
                let _ = WaitForSingleObject(event.0, millis);
            }
        } else {
            thread::sleep(timeout);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    U8,
    I16,
    I24,
    I32,
    F32,
}

impl Kind {
    fn bytes(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }
}

#[derive(Clone, Copy)]
struct Format {
    rate: u32,
    channels: u16,
    kind: Kind,
    block_align: u16,
}

impl Format {
    /// 安全前提：`raw` 指向一个有效的 `WAVEFORMATEX`，扩展格式还要有完整 `cbSize`。
    unsafe fn from_mix(raw: *const WAVEFORMATEX) -> Result<Self, Error> {
        if raw.is_null() {
            return Err(Error::Backend("扬声器没有返回音频格式".into()));
        }
        let wave = unsafe { &*raw };
        let tag = wave.wFormatTag;
        let channels = wave.nChannels;
        let rate = wave.nSamplesPerSec;
        let block_align = wave.nBlockAlign;
        let bits = wave.wBitsPerSample;
        if channels == 0 || rate == 0 || block_align == 0 {
            return Err(Error::Backend("扬声器音频格式无效".into()));
        }

        let kind = if tag == WAVE_FORMAT_EXTENSIBLE {
            if wave.cbSize < 22 {
                return Err(Error::Backend("扩展音频格式过短".into()));
            }
            let ext = unsafe { &*(raw as *const WAVEFORMATEXTENSIBLE) };
            let sub = ext.SubFormat;
            if sub == SUBTYPE_IEEE_FLOAT {
                if bits != 32 {
                    return Err(Error::Backend(format!("不支持的浮点位深 {bits}")));
                }
                Kind::F32
            } else if sub == SUBTYPE_PCM {
                pcm_kind(bits)?
            } else {
                return Err(Error::Backend(format!("不支持的扬声器子格式 {sub:?}")));
            }
        } else if tag == WAVE_FORMAT_IEEE_FLOAT {
            if bits != 32 {
                return Err(Error::Backend(format!("不支持的浮点位深 {bits}")));
            }
            Kind::F32
        } else if tag == WAVE_FORMAT_PCM {
            pcm_kind(bits)?
        } else {
            return Err(Error::Backend(format!("不支持的扬声器格式 0x{tag:04x}")));
        };

        if usize::from(block_align) != usize::from(channels) * kind.bytes() {
            return Err(Error::Backend(format!(
                "扬声器块大小不匹配: {channels} 声道 x {} 字节 != {block_align}",
                kind.bytes()
            )));
        }

        Ok(Self {
            rate,
            channels,
            kind,
            block_align,
        })
    }

    fn decode(&self, bytes: &[u8], out: &mut Vec<f32>) {
        out.clear();
        out.reserve(bytes.len() / self.kind.bytes().max(1));
        match self.kind {
            Kind::U8 => {
                for &byte in bytes {
                    out.push((f32::from(byte) - 128.0) / 128.0);
                }
            }
            Kind::I16 => {
                for chunk in bytes.as_chunks::<2>().0 {
                    let sample = i16::from_le_bytes(*chunk);
                    out.push(f32::from(sample) / 32_768.0);
                }
            }
            Kind::I24 => {
                for chunk in bytes.as_chunks::<3>().0 {
                    let sample = i32::from_le_bytes([0, chunk[0], chunk[1], chunk[2]]) >> 8;
                    out.push(sample as f32 / 8_388_608.0);
                }
            }
            Kind::I32 => {
                for chunk in bytes.as_chunks::<4>().0 {
                    out.push(i32::from_le_bytes(*chunk) as f32 / 2_147_483_648.0);
                }
            }
            Kind::F32 => {
                for chunk in bytes.as_chunks::<4>().0 {
                    out.push(f32::from_le_bytes(*chunk));
                }
            }
        }
    }
}

fn pcm_kind(bits: u16) -> Result<Kind, Error> {
    match bits {
        8 => Ok(Kind::U8),
        16 => Ok(Kind::I16),
        24 => Ok(Kind::I24),
        32 => Ok(Kind::I32),
        _ => Err(Error::Backend(format!("不支持的 PCM 位深 {bits}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(kind: Kind) -> Format {
        Format {
            rate: 48_000,
            channels: 2,
            kind,
            block_align: 2 * kind.bytes() as u16,
        }
    }

    #[test]
    fn decodes_float() {
        let mut bytes = Vec::new();
        for sample in [1.0f32, -0.5] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let mut out = Vec::new();
        format(Kind::F32).decode(&bytes, &mut out);
        assert_eq!(out, vec![1.0, -0.5]);
    }

    #[test]
    fn decodes_pcm16() {
        let mut bytes = Vec::new();
        for sample in [-32_768i16, 16_384] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let mut out = Vec::new();
        format(Kind::I16).decode(&bytes, &mut out);
        assert_eq!(out, vec![-1.0, 0.5]);
    }

    #[test]
    fn decodes_pcm24() {
        let mut bytes = Vec::new();
        for sample in [-8_388_608i32, 4_194_304] {
            bytes.extend_from_slice(&sample.to_le_bytes()[..3]);
        }
        let mut out = Vec::new();
        format(Kind::I24).decode(&bytes, &mut out);
        assert_eq!(out, vec![-1.0, 0.5]);
    }

    #[test]
    fn decodes_pcm32() {
        let mut bytes = Vec::new();
        for sample in [i32::MIN, 1_073_741_824] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let mut out = Vec::new();
        format(Kind::I32).decode(&bytes, &mut out);
        assert_eq!(out, vec![-1.0, 0.5]);
    }

    #[test]
    fn reads_pcm16_mix_format() {
        let wave = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: 2,
            nSamplesPerSec: 44_100,
            nAvgBytesPerSec: 176_400,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let format = unsafe { Format::from_mix(&wave) }.expect("pcm16");
        assert_eq!(format.rate, 44_100);
        assert_eq!(format.channels, 2);
        assert_eq!(format.kind, Kind::I16);
    }

    #[test]
    fn reads_extensible_float_mix_format() {
        let ext = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                nChannels: 2,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 384_000,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: 3,
            SubFormat: SUBTYPE_IEEE_FLOAT,
        };
        let format = unsafe { Format::from_mix(&ext.Format) }.expect("float32");
        assert_eq!(format.rate, 48_000);
        assert_eq!(format.kind, Kind::F32);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "需要系统正在播放声音"]
    fn loopback_is_continuous() {
        let _com = Com::init().expect("com");
        let enumerator = enumerator().expect("enumerator");
        let mut session = Session::open(&enumerator).expect("session");
        let rate = session.rate();
        let channels = usize::from(session.channels());
        let mut pcm = Vec::new();
        let mut packets = 0u32;
        let mut frames = 0u64;
        let mut breaks = 0u32;
        let mut first = true;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            session
                .drain(&mut pcm, |data, discontinuity| {
                    packets += 1;
                    frames += (data.len() / channels) as u64;
                    if discontinuity && !first {
                        breaks += 1;
                    }
                    first = false;
                })
                .expect("drain");
            session.wait(Duration::from_millis(5));
        }
        println!(
            "rate={rate} channels={channels} packets={packets} frames={frames} breaks={breaks} elapsed={:?}",
            start.elapsed()
        );
        assert_eq!(breaks, 0, "loopback data had gaps");
        assert!(
            frames > u64::from(rate) * 2,
            "only {frames} frames captured"
        );
    }
}
