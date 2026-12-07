//! "Hear myself" on the shortest shared mode period the headphones allow. Shared mode, so
//! other programs keep playing on them.
use windows::core::{Result, HSTRING};
use windows::Win32::Media::Audio::{IAudioClient3, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

// how many incoming blocks wait on top of one period, against late wake-ups
const SPARE_BLOCKS: usize = 2;
// the queue length is averaged over about this many writes before it is corrected
const AVERAGE_OVER: f32 = 200.0;

pub struct FastOutput {
    client: IAudioClient3,
    render: IAudioRenderClient,
    rate: usize,
    channels: usize,
    period: usize,
    capacity: usize,
    usual_queue: f32,
    block: Vec<f32>,
}

impl FastOutput {
    /// None when the device does not mix 32 bit float at `rate`.
    pub fn open(device_id: &str, rate: usize) -> Result<Option<Self>> {
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient3 = all.GetDevice(&HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let (mix_rate, bits, channels) = ((*format).nSamplesPerSec as usize, (*format).wBitsPerSample, (*format).nChannels as usize);
            if mix_rate != rate || bits != 32 {
                CoTaskMemFree(Some(format as *const _));
                return Ok(None);
            }
            let (mut default, mut fundamental, mut min, mut max) = (0u32, 0u32, 0u32, 0u32);
            let started = client
                .GetSharedModeEnginePeriod(format, &mut default, &mut fundamental, &mut min, &mut max)
                .and_then(|_| client.InitializeSharedAudioStream(0, min, format, None));
            CoTaskMemFree(Some(format as *const _));
            started?;
            let render: IAudioRenderClient = client.GetService()?;
            let capacity = client.GetBufferSize()? as usize;
            client.Start()?;
            Ok(Some(FastOutput { client, render, rate, channels, period: min as usize, capacity, usual_queue: 0.0, block: Vec::new() }))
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
        let wanted = self.period + SPARE_BLOCKS * mono.len();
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

    /// The microphone and the headphones each count time themselves, so the queue slowly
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
