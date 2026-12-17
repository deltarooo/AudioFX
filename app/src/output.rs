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
// a jump in the queue (a late wake-up, a mic that sends bursts) is seen within this many writes
const NOTICE_OVER: f32 = 20.0;
// past this many milliseconds too much, the extra goes in a second or two instead of a minute
const CATCH_UP_MS: usize = 15;
// a block is shortened by at most this fraction while catching up, a pitch change nobody hears
const MAX_SQUEEZE: usize = 20;
const STEADY_BUFFER_MS: usize = 60;
// a fast output whose buffer can't hold two 10 ms mic blocks would cut most of each one off
const FAST_MIN_BUFFER_MS: usize = 20;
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
    recent_queue: f32,
    /// Incoming blocks average out to this many frames, some mics send uneven bursts.
    usual_block: f32,
    block: Vec<f32>,
    fast: bool,
    stats: Stats,
}

/// What an output went through since the log last asked.
#[derive(Default)]
struct Stats {
    longest_queue: usize,
    skipped: u32,
    ran_dry: u32,
    trimmed: usize,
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

    // some drivers turn down the shortest period or give it a tiny buffer, the steady way then still works
    fn open(device_id: &str, rate: usize, fast: bool) -> Result<Self> {
        match Self::try_open(device_id, rate, fast) {
            Ok(out) if !fast || out.capacity >= rate * FAST_MIN_BUFFER_MS / 1000 => Ok(out),
            Err(error) if !fast => Err(error),
            _ => Self::try_open(device_id, rate, false),
        }
    }

    fn try_open(device_id: &str, rate: usize, fast: bool) -> Result<Self> {
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient3 = all.GetDevice(&HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let (mix_rate, bits, channels) = ((*format).nSamplesPerSec as usize, (*format).wBitsPerSample, (*format).nChannels as usize);
            let fast = fast && mix_rate == rate && bits == 32;
            let opened = if fast {
                start_fast(&client, format).map(|period| (period, channels))
            } else {
                start_steady(&client, rate).map(|period| (period, STEADY_CHANNELS))
            };
            CoTaskMemFree(Some(format as *const _));
            let (period, channels) = opened?;
            let render: IAudioRenderClient = client.GetService()?;
            let capacity = client.GetBufferSize()? as usize;
            client.Start()?;
            Ok(Output { client, render, rate, channels, period, capacity, usual_queue: 0.0, recent_queue: 0.0, usual_block: 0.0, block: Vec::new(), fast, stats: Stats::default() })
        }
    }

    /// How often Windows collects from this output, in milliseconds.
    pub fn period_ms(&self) -> f32 {
        self.period as f32 * 1000.0 / self.rate as f32
    }

    /// "fast, 2.7 ms period, 22.0 ms buffer", for the log.
    pub fn describe(&self) -> String {
        format!("{}, {:.1} ms period, {:.1} ms buffer", if self.fast { "fast" } else { "steady" }, self.period_ms(), self.ms(self.capacity))
    }

    /// What happened since the last call, for the log.
    pub fn take_stats(&mut self) -> String {
        let s = std::mem::take(&mut self.stats);
        format!("queue up to {:.1} ms, {} blocks skipped, ran dry {} times, {} samples trimmed", self.ms(s.longest_queue), s.skipped, s.ran_dry, s.trimmed)
    }

    fn ms(&self, frames: usize) -> f32 {
        frames as f32 * 1000.0 / self.rate as f32
    }

    pub fn write(&mut self, mono: &[f32], volume: f32) -> Result<()> {
        if mono.is_empty() {
            return Ok(());
        }
        if self.usual_block == 0.0 {
            self.usual_block = mono.len() as f32;
        }
        self.usual_block += (mono.len() as f32 - self.usual_block) / AVERAGE_OVER;
        // a short period comes with a small buffer, a block still has to fit on top
        let wanted = (self.period + SPARE_BLOCKS * self.usual_block as usize).min(self.capacity.saturating_sub(mono.len()));
        let queued = unsafe { self.client.GetCurrentPadding()? } as usize;
        self.stats.longest_queue = self.stats.longest_queue.max(queued);
        if queued > 2 * wanted {
            self.stats.skipped += 1;
            return Ok(());
        }
        self.block.clear();
        if queued == 0 {
            self.stats.ran_dry += 1;
            // ran dry, or just opened: start over with the wanted amount waiting
            self.block.resize(wanted, 0.0);
            self.usual_queue = wanted as f32;
            self.recent_queue = wanted as f32;
        }
        self.usual_queue += (queued as f32 - self.usual_queue) / AVERAGE_OVER;
        self.recent_queue += (queued as f32 - self.recent_queue) / NOTICE_OVER;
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
        let extra = self.recent_queue - wanted;
        let most = self.block.len() / MAX_SQUEEZE;
        if extra > (self.rate * CATCH_UP_MS / 1000) as f32 && most > 0 {
            let drop = ((extra / NOTICE_OVER) as usize).clamp(1, most);
            squeeze(&mut self.block, drop);
            self.stats.trimmed += drop;
            self.recent_queue -= drop as f32;
            self.usual_queue = self.usual_queue.min(self.recent_queue);
            return;
        }
        let slack = self.period as f32 / 4.0;
        let last = self.block.len() - 1;
        if self.usual_queue > wanted + slack && last > 0 {
            let merged = (self.block[last - 1] + self.block[last]) / 2.0;
            self.block.truncate(last);
            self.block[last - 1] = merged;
            self.stats.trimmed += 1;
            self.usual_queue -= 1.0;
        } else if self.usual_queue < wanted - slack && last > 0 {
            let between = (self.block[last - 1] + self.block[last]) / 2.0;
            self.block.insert(last, between);
            self.usual_queue += 1.0;
        }
    }
}

/// Takes `count` samples out of a block, spread over it, each one blended into its neighbour.
fn squeeze(block: &mut Vec<f32>, count: usize) {
    let len = block.len();
    for k in (1..=count).rev() {
        let at = (k * len / (count + 1)).max(1);
        block[at - 1] = (block[at - 1] + block[at]) / 2.0;
        block.remove(at);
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

#[cfg(test)]
mod tests {
    #[test]
    fn squeezing_spreads_the_cut_and_keeps_the_ends() {
        let mut block: Vec<f32> = (0..100).map(|i| i as f32).collect();
        super::squeeze(&mut block, 5);
        assert_eq!(block.len(), 95);
        assert_eq!((block[0], block[94]), (0.0, 99.0));
        // no jump anywhere bigger than the one blended step
        assert!(block.windows(2).all(|w| w[1] - w[0] <= 1.5 && w[1] > w[0]));
    }
}

