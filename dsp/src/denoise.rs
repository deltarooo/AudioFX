use nnnoiseless::DenoiseState;
use std::collections::VecDeque;

const FRAME: usize = DenoiseState::FRAME_SIZE;
// keep passing audio this long after the last frame that looked like voice
const GRACE_FRAMES: usize = 20;

/// RNNoise with the same "is this a voice" gate the Linux plugin's Strength slider controls.
pub struct Denoiser {
    state: Box<DenoiseState<'static>>,
    on: bool,
    threshold: f32,
    input: Vec<f32>,
    output: VecDeque<f32>,
    since_voice: usize,
}

impl Denoiser {
    pub fn new() -> Self {
        Denoiser { state: DenoiseState::new(), on: false, threshold: 0.5, input: Vec::with_capacity(FRAME), output: VecDeque::new(), since_voice: GRACE_FRAMES }
    }

    pub fn set(&mut self, on: bool, threshold: f32) {
        if on != self.on {
            self.input.clear();
            self.output.clear();
            self.output.extend(std::iter::repeat(0.0).take(FRAME));
            self.since_voice = GRACE_FRAMES;
        }
        self.on = on;
        self.threshold = threshold;
    }

    pub fn latency(&self) -> usize {
        if self.on { FRAME } else { 0 }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.on {
            return;
        }
        let mut frame = [0.0f32; FRAME];
        for s in buf.iter_mut() {
            // the model works on 16 bit sample values
            self.input.push(*s * 32768.0);
            if self.input.len() == FRAME {
                let voice = self.state.process_frame(&mut frame, &self.input);
                self.input.clear();
                if voice >= self.threshold {
                    self.since_voice = 0;
                } else {
                    self.since_voice += 1;
                }
                let pass = self.threshold <= 0.0 || self.since_voice < GRACE_FRAMES;
                self.output.extend(frame.iter().map(|v| if pass { v / 32768.0 } else { 0.0 }));
            }
            // primed with one frame of silence in set(), so there is always a sample ready
            *s = self.output.pop_front().unwrap_or(0.0);
        }
    }
}
