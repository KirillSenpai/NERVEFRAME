// SPDX-License-Identifier: MIT OR Apache-2.0
//! One short, original two-tone tick. AudioTrack and all audio JNI calls run
//! on a dedicated thread. A congested queue simply skips late feedback.
use android_activity::AndroidApp;
use anyhow::{Result, ensure};
use jni::{JavaVM, objects::JValue};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SAMPLE_RATE: i32 = 48_000;
const SAMPLES: i32 = 2_880;

pub struct InterfaceSound {
    tx: Option<SyncSender<Instant>>,
    worker: Option<JoinHandle<()>>,
}

impl InterfaceSound {
    pub fn start(app: &AndroidApp) -> Option<Self> {
        // SAFETY: Android owns the JavaVM for the lifetime of the app. The
        // worker is joined before the Android activity can be dropped.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.ok()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("interface-audio".into()).spawn(move || {
            if let Err(error) = audio_loop(vm, rx) {
                crate::log_message(5, &format!("interface_audio=unavailable error={error:#}"));
            }
        }).ok()?;
        Some(Self { tx: Some(tx), worker: Some(worker) })
    }

    pub fn select(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(Instant::now());
        }
    }
}

impl Drop for InterfaceSound {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn audio_loop(vm: JavaVM, rx: Receiver<Instant>) -> Result<()> {
    let mut env = vm.attach_current_thread()?;
    // STREAM_MUSIC, CHANNEL_OUT_MONO, ENCODING_PCM_16BIT, MODE_STATIC.
    let track = env.new_object("android/media/AudioTrack", "(IIIIII)V", &[
        JValue::Int(3), JValue::Int(SAMPLE_RATE), JValue::Int(4),
        JValue::Int(2), JValue::Int(SAMPLES * 2), JValue::Int(0),
    ])?;
    let result = (|| -> Result<()> {
        let pcm: Vec<i16> = (0..SAMPLES).map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let phase = std::f32::consts::TAU * t;
            let envelope = (t / 0.003).min(1.0) * (-85.0 * t).exp();
            let tone = (phase * 880.0).sin() + 0.38 * (phase * 1320.0).sin();
            (tone * envelope * 2300.0) as i16
        }).collect();
        let samples = env.new_short_array(SAMPLES)?;
        env.set_short_array_region(&samples, 0, &pcm)?;
        let written = env.call_method(&track, "write", "([SII)I", &[
            JValue::Object(samples.as_ref()), JValue::Int(0), JValue::Int(SAMPLES),
        ])?.i()?;
        ensure!(written == SAMPLES, "incomplete interface PCM buffer");
        let mut played = false;
        while let Ok(when) = rx.recv() {
            if when.elapsed() > Duration::from_millis(75) { continue; }
            if played {
                env.call_method(&track, "stop", "()V", &[])?;
                env.call_method(&track, "setPlaybackHeadPosition", "(I)I", &[JValue::Int(0)])?;
            }
            env.call_method(&track, "play", "()V", &[])?;
            played = true;
        }
        Ok(())
    })();
    if env.exception_check().unwrap_or(false) { let _ = env.exception_clear(); }
    let _ = env.call_method(&track, "release", "()V", &[]);
    result
}
