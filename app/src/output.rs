//! Where the voice goes: the cable and "hear myself". Shared mode, so other programs keep
//! playing on the same device.
use windows::core::{Result, HSTRING};
use windows::Win32::Media::Audio::{
    IAudioClient3, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

// how many incoming blocks wait on top of one period, against late wake-ups
const SPARE_BLOCKS: usize = 2;
// the queue length is averaged over about this many writes before it is corrected
const AVERAGE_OVER: f32 = 200.0;
const STEADY_BUFFER_MS: usize = 60;
const STEADY_CHANNELS: usize = 2;
const FORMAT_FLOAT: u16 = 3;
const SAMPLE_BYTES: usize = 4;
// Windows counts audio time in 100 ns units
const UNITS_PER_MS: usize = 10_000;

pub struct Output {
    client: IAudioClient3,
    render: IAudioRenderClient,
    rate: usize,
    channels: usize,
    period: usize,
    capacity: usize,
    usual_queue: f32,
    block: Vec<f32>,
}

impl Output {
    /// Windows' usual period and a roomy buffer, converted to whatever the device mixes at.
    pub fn open_steady(device_id: &str, rate: usize) -> Result<Self> {
        Self::open(device_id, rate, false)
    }

    /// The shortest period the device allows, or a steady one when it doesn't mix at `rate`.
    pub fn open_fast(device_id: &str, rate: usize) -> Result<Self> {
        Self::open(device_id, rate, true)
    }

    // some drivers turn down the shortest period, the steady way then still works
    fn open(device_id: &str, rate: usize, fast: bool) -> Result<Self> {
        Self::try_open(device_id, rate, fast).or_else(|error| if fast { Self::try_open(device_id, rate, false) } else { Err(error) })
    }

    fn try_open(device_id: &str, rate: usize, fast: bool) -> Result<Self> {
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient3 = all.GetDevice(&HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let (mix_rate, bits, channels) = ((*format).nSamplesPerSec as usize, (*format).wBitsPerSample, (*format).nChannels as usize);
            let opened = if fast && mix_rate == rate && bits == 32 {
                start_fast(&client, format).map(|period| (period, channels))
            } else {
                start_steady(&client, rate).map(|period| (period, STEADY_CHANNELS))
            };
            CoTaskMemFree(Some(format as *const _));
            let (period, channels) = opened?;
            let render: IAudioRenderClient = client.GetService()?;
            let capacity = client.GetBufferSize()? as usize;
            client.Start()?;
            Ok(Output { client, render, rate, channels, period, capacity, usual_queue: 0.0, block: Vec::new() })
        }
    }

    /// How often Windows collects from this output, in milliseconds.
    pub fn period_ms(&self) -> f32 {
        self.period as f32 * 1000.0 / self.rate as f32
    }

    pub fn write(&mut self, mono: &[f32], volume: f32) -> Result<()> {
        if mono.is_empty() {
            return Ok(());
        }
        // a short period comes with a small buffer, a block still has to fit on top
        let wanted = (self.period + SPARE_BLOCKS * mono.len()).min(self.capacity.saturating_sub(mono.len()));
        let queued = unsafe { self.client.GetCurrentPadding()? } as usize;
        if queued > 2 * wanted {
            return Ok(());
        }
        self.block.clear();
        if queued == 0 {
            // ran dry, or just opened: start over with the wanted amount waiting
            self.block.resize(wanted, 0.0);
            self.usual_queue = wanted as f32;
        }
        self.usual_queue += (queued as f32 - self.usual_queue) / AVERAGE_OVER;
        self.block.extend(mono.iter().map(|s| s * volume));
        self.follow_clock(wanted as f32);

        let frames = self.block.len().min(self.capacity.saturating_sub(queued));
        unsafe {
            let data = self.render.GetBuffer(frames as u32)?;
            let out = std::slice::from_raw_parts_mut(data as *mut f32, frames * self.channels);
            for (frame, sample) in out.chunks_exact_mut(self.channels).zip(&self.block) {
                frame.fill(*sample);
            }
            self.render.ReleaseBuffer(frames as u32, 0)
        }
    }

    /// The microphone and the output each count time themselves, so the queue slowly
    /// grows or shrinks. One sample less or more per block keeps it in place.
    fn follow_clock(&mut self, wanted: f32) {
        let slack = self.period as f32 / 4.0;
        let last = self.block.len() - 1;
        if self.usual_queue > wanted + slack && last > 0 {
            let merged = (self.block[last - 1] + self.block[last]) / 2.0;
            self.block.truncate(last);
            self.block[last - 1] = merged;
            self.usual_queue -= 1.0;
        } else if self.usual_queue < wanted - slack && last > 0 {
            let between = (self.block[last - 1] + self.block[last]) / 2.0;
            self.block.insert(last, between);
            self.usual_queue += 1.0;
        }
    }
}

/// Opens on the device's own format and shortest period. Returns the period in frames.
unsafe fn start_fast(client: &IAudioClient3, format: *const WAVEFORMATEX) -> Result<usize> {
    let (mut default, mut fundamental, mut min, mut max) = (0u32, 0u32, 0u32, 0u32);
    client.GetSharedModeEnginePeriod(format, &mut default, &mut fundamental, &mut min, &mut max)?;
    client.InitializeSharedAudioStream(0, min, format, None)?;
    Ok(min as usize)
}

/// Opens at `rate` and leaves the conversion to Windows. Returns the period in frames.
unsafe fn start_steady(client: &IAudioClient3, rate: usize) -> Result<usize> {
    let frame_bytes = STEADY_CHANNELS * SAMPLE_BYTES;
    let format = WAVEFORMATEX {
        wFormatTag: FORMAT_FLOAT,
        nChannels: STEADY_CHANNELS as u16,
        nSamplesPerSec: rate as u32,
        nAvgBytesPerSec: (rate * frame_bytes) as u32,
        nBlockAlign: frame_bytes as u16,
        wBitsPerSample: (SAMPLE_BYTES * 8) as u16,
        cbSize: 0,
    };
    let mut period = 0i64;
    client.GetDevicePeriod(Some(&mut period), None)?;
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, (STEADY_BUFFER_MS * UNITS_PER_MS) as i64, 0, &format, None)?;
    Ok(period as usize * rate / (1000 * UNITS_PER_MS))
}
