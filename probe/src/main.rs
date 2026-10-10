// Plays a sine on an output device and records that device's loopback at the same time,
// then prints what came back. Usage: probe [list | <part of the device name>]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};

fn main() {
    let host = cpal::default_host();
    let arg = std::env::args().nth(1).unwrap_or_default();
    if arg == "list" {
        for d in host.output_devices().unwrap() {
            println!("out: {}", d.name().unwrap_or_default());
        }
        for d in host.input_devices().unwrap() {
            println!("in:  {}", d.name().unwrap_or_default());
        }
        return;
    }
    let device = host
        .output_devices()
        .unwrap()
        .find(|d| d.name().map(|n| n.contains(&arg)).unwrap_or(false))
        .expect("no such output device");
    let config = device.default_output_config().unwrap();
    println!("device: {} {:?}", device.name().unwrap(), config);
    let channels = config.channels() as usize;
    let rate = config.sample_rate().0 as f32;
    let amp = 0.5f32;

    let peak = Arc::new(Mutex::new((0.0f32, 0usize)));
    let seen = peak.clone();
    let capture = device
        .build_input_stream(
            &config.clone().into(),
            move |data: &[f32], _| {
                let mut p = seen.lock().unwrap();
                for &s in data {
                    p.0 = p.0.max(s.abs());
                }
                p.1 += data.len();
            },
            |e| eprintln!("capture error: {e}"),
            None,
        )
        .expect("loopback stream");

    let mut phase = 0.0f32;
    let play = device
        .build_output_stream(
            &config.into(),
            move |data: &mut [f32], _| {
                for frame in data.chunks_mut(channels) {
                    let v = amp * (phase * std::f32::consts::TAU).sin();
                    phase = (phase + 440.0 / rate).fract();
                    for s in frame {
                        *s = v;
                    }
                }
            },
            |e| eprintln!("play error: {e}"),
            None,
        )
        .expect("output stream");

    capture.play().unwrap();
    play.play().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    let p = peak.lock().unwrap();
    let db = |v: f32| 20.0 * v.max(1e-9).log10();
    println!("played peak {:.1} dB, loopback peak {:.1} dB over {} samples", db(amp), db(p.0), p.1);
    println!("difference {:.1} dB", db(p.0) - db(amp));
}
