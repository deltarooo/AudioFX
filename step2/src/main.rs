// Delay test on raw WASAPI: stand-in mic -> our process -> VB-Cable -> what an app records.
// Usage: step2 engine|cable [render buffer ms] [max queued ms]
//   engine: clicks play on the digital output, its loopback is the stand-in microphone
//   cable:  clicks go straight into the cable, to see what the cable alone costs
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use wasapi::*;

const RATE: usize = 48000;
const CH: usize = 2;
const SOURCE: &str = "Digital Output";
const CABLE_IN: &str = "CABLE Input";
const CABLE_OUT: &str = "CABLE Output";

type Marks = Arc<Mutex<Vec<f64>>>;

fn device(direction: Direction, part: &str) -> Device {
    let all = DeviceCollection::new(&direction).unwrap();
    for d in &all {
        let d = d.unwrap();
        if d.get_friendlyname().unwrap_or_default().contains(part) {
            return d;
        }
    }
    panic!("no device matching {part}");
}

fn format() -> WaveFormat {
    WaveFormat::new(32, 32, &SampleType::Float, RATE, CH, None)
}

fn samples(bytes: &mut VecDeque<u8>) -> Vec<f32> {
    let n = bytes.len() / 4;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let b = [bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap()];
        out.push(f32::from_le_bytes(b));
    }
    out
}

// first sample of every click, timed by counting back from the end of the block
fn mark_clicks(frames: &[f32], now: f64, threshold: f32, quiet: &mut usize, marks: &Marks) {
    let total = frames.len() / CH;
    for i in 0..total {
        if frames[i * CH].abs() > threshold && *quiet > RATE / 10 {
            marks.lock().unwrap().push(now - (total - i) as f64 / RATE as f64);
            *quiet = 0;
        } else {
            *quiet += 1;
        }
    }
}

fn play_clicks(name: &'static str, start: Instant, written: Option<Marks>) {
    thread::spawn(move || {
        initialize_mta().ok().unwrap();
        let mut client = device(Direction::Render, name).get_iaudioclient().unwrap();
        let (_, min) = client.get_device_period().unwrap();
        client.initialize_client(&format(), &Direction::Render, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min }).unwrap();
        let event = client.set_get_eventhandle().unwrap();
        let render = client.get_audiorenderclient().unwrap();
        client.start_stream().unwrap();
        let mut n = 0usize;
        loop {
            let space = client.get_available_space_in_frames().unwrap() as usize;
            let mut bytes = Vec::with_capacity(space * CH * 4);
            for _ in 0..space {
                let v: f32 = if n % (RATE / 2) < 8 { 0.8 } else { 0.0 };
                // the moment the click is handed to Windows, before any buffering
                if n % (RATE / 2) == 0 {
                    if let Some(w) = &written {
                        w.lock().unwrap().push(start.elapsed().as_secs_f64());
                    }
                }
                n += 1;
                for _ in 0..CH {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
            render.write_to_device(space, &bytes, None).unwrap();
            if event.wait_for_event(1000).is_err() {
                break;
            }
        }
    });
}

// records `name` (loopback when it is an output) and notes when clicks arrive
fn listen(name: &'static str, output_side: bool, threshold: f32, start: Instant, marks: Marks) {
    thread::spawn(move || {
        initialize_mta().ok().unwrap();
        let dir = if output_side { Direction::Render } else { Direction::Capture };
        let mut client = device(dir, name).get_iaudioclient().unwrap();
        let (_, min) = client.get_device_period().unwrap();
        client.initialize_client(&format(), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min }).unwrap();
        let event = client.set_get_eventhandle().unwrap();
        let capture = client.get_audiocaptureclient().unwrap();
        client.start_stream().unwrap();
        let mut bytes = VecDeque::new();
        let mut quiet = RATE;
        loop {
            if event.wait_for_event(1000).is_err() {
                continue;
            }
            while capture.get_next_packet_size().unwrap().unwrap_or(0) > 0 {
                capture.read_from_device_to_deque(&mut bytes).unwrap();
            }
            let now = start.elapsed().as_secs_f64();
            let frames = samples(&mut bytes);
            mark_clicks(&frames, now, threshold, &mut quiet, &marks);
        }
    });
}

// the part that will become the real thing: capture, process, push into the cable right away
fn engine(from: &'static str, from_output: bool, to: &'static str, start: Instant, heard: Marks, render_ms: i64, max_queue_ms: usize, stats: Arc<Mutex<(usize, usize, usize)>>) {
    thread::spawn(move || {
        initialize_mta().ok().unwrap();
        let mut mic = device(if from_output { Direction::Render } else { Direction::Capture }, from).get_iaudioclient().unwrap();
        let (def, min) = mic.get_device_period().unwrap();
        println!("source periods: default {:.1} ms, minimum {:.1} ms", def as f64 / 1e4, min as f64 / 1e4);
        mic.initialize_client(&format(), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min }).unwrap();
        let event = mic.set_get_eventhandle().unwrap();
        let capture = mic.get_audiocaptureclient().unwrap();

        let mut out = device(Direction::Render, to).get_iaudioclient().unwrap();
        let (cdef, cmin) = out.get_device_period().unwrap();
        println!("sink periods: default {:.1} ms, minimum {:.1} ms", cdef as f64 / 1e4, cmin as f64 / 1e4);
        out.initialize_client(&format(), &Direction::Render, &StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: render_ms * 10_000 }).unwrap();
        let render = out.get_audiorenderclient().unwrap();
        println!("sink render buffer: {} frames", out.get_buffer_size().unwrap());

        mic.start_stream().unwrap();
        out.start_stream().unwrap();
        let mut bytes = VecDeque::new();
        let mut quiet = RATE;
        let max_queue = max_queue_ms * RATE / 1000;
        loop {
            if event.wait_for_event(1000).is_err() {
                continue;
            }
            while capture.get_next_packet_size().unwrap().unwrap_or(0) > 0 {
                capture.read_from_device_to_deque(&mut bytes).unwrap();
            }
            let now = start.elapsed().as_secs_f64();
            let mut frames = samples(&mut bytes);
            mark_clicks(&frames, now, 0.3, &mut quiet, &heard);
            for s in frames.iter_mut() {
                *s *= 0.5;
            }
            let mut s = stats.lock().unwrap();
            let queued = out.get_current_padding().unwrap() as usize;
            s.0 = s.0.max(queued);
            // what is already waiting in the cable is delay, so don't let it build up
            if queued > max_queue {
                s.1 += frames.len() / CH;
                continue;
            }
            let space = out.get_available_space_in_frames().unwrap() as usize;
            let n = (frames.len() / CH).min(space);
            if n < frames.len() / CH {
                s.2 += frames.len() / CH - n;
            }
            let raw: Vec<u8> = frames[..n * CH].iter().flat_map(|v| v.to_le_bytes()).collect();
            render.write_to_device(n, &raw, None).unwrap();
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("engine");
    let render_ms: i64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
    let max_queue_ms: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(30);
    let start = Instant::now();
    let sent: Marks = Arc::new(Mutex::new(Vec::new()));
    let got: Marks = Arc::new(Mutex::new(Vec::new()));
    let stats = Arc::new(Mutex::new((0usize, 0usize, 0usize)));

    listen(CABLE_OUT, false, 0.1, start, got.clone());
    if mode == "loop" {
        // reference: an ordinary output and its own loopback, no cable involved
        got.lock().unwrap().clear();
        let direct: Marks = Arc::new(Mutex::new(Vec::new()));
        listen(SOURCE, true, 0.3, start, direct.clone());
        thread::sleep(Duration::from_millis(300));
        play_clicks(SOURCE, start, Some(sent.clone()));
        thread::sleep(Duration::from_secs(6));
        let (s, g) = (sent.lock().unwrap(), direct.lock().unwrap());
        let d: Vec<f64> = g.iter().filter_map(|&t| s.iter().filter(|&&x| x <= t && t - x < 0.4).last().map(|&x| (t - x) * 1000.0)).collect();
        println!("output to its own loopback: {} clicks, mean {:.1} ms", d.len(), d.iter().sum::<f64>() / d.len().max(1) as f64);
        return;
    }
    if mode == "monitor" {
        // "hear myself": a real capture device in (the cable's output, fed with clicks),
        // straight out to an ordinary output, timed at that output's loopback
        got.lock().unwrap().clear();
        let ear: Marks = Arc::new(Mutex::new(Vec::new()));
        listen(SOURCE, true, 0.1, start, ear.clone());
        engine(CABLE_OUT, false, SOURCE, start, sent.clone(), render_ms, max_queue_ms, stats.clone());
        thread::sleep(Duration::from_millis(300));
        play_clicks(CABLE_IN, start, None);
        thread::sleep(Duration::from_secs(8));
        let (s, g) = (sent.lock().unwrap(), ear.lock().unwrap());
        let mut d: Vec<f64> = g.iter().filter_map(|&t| s.iter().filter(|&&x| x <= t + 0.005 && t - x < 0.4).last().map(|&x| (t - x) * 1000.0)).collect();
        d.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("monitor: clicks in {}, heard {}", s.len(), g.len());
        if !d.is_empty() {
            println!("from our program receiving it to the output: mean {:.1} ms, min {:.1}, max {:.1}", d.iter().sum::<f64>() / d.len() as f64, d[0], d[d.len() - 1]);
        }
        let st = stats.lock().unwrap();
        println!("most queued at the output {:.1} ms, dropped {} frames, no room for {} frames", st.0 as f64 * 1000.0 / RATE as f64, st.1, st.2);
        return;
    }
    if mode == "cable" {
        thread::sleep(Duration::from_millis(300));
        play_clicks(CABLE_IN, start, Some(sent.clone()));
    } else {
        engine(SOURCE, true, CABLE_IN, start, sent.clone(), render_ms, max_queue_ms, stats.clone());
        thread::sleep(Duration::from_millis(300));
        play_clicks(SOURCE, start, None);
    }
    thread::sleep(Duration::from_secs(8));

    let sent = sent.lock().unwrap();
    let got = got.lock().unwrap();
    let mut delays: Vec<f64> = got
        .iter()
        .filter_map(|&t| sent.iter().filter(|&&s| s <= t + 0.005 && t - s < 0.4).last().map(|&s| (t - s) * 1000.0))
        .collect();
    delays.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("mode {mode}: clicks in {}, out {}", sent.len(), got.len());
    if !delays.is_empty() {
        let mean = delays.iter().sum::<f64>() / delays.len() as f64;
        println!("delay: mean {mean:.1} ms, min {:.1}, max {:.1}", delays[0], delays[delays.len() - 1]);
    }
    let s = stats.lock().unwrap();
    println!("most queued in cable {:.1} ms, dropped {} frames, no room for {} frames", s.0 as f64 * 1000.0 / RATE as f64, s.1, s.2);
}
