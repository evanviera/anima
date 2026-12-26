//! Linux. The library is looked for at run time: every desktop has it, and a
//! system without it only loses the sound.

use super::Shared;
use libloading::{Library, Symbol};
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Pcm = *mut c_void;

const RATE: u32 = 48_000;
/// Samples handed over at a time: 10 ms.
const CHUNK: usize = 480;
/// Microseconds that the device may keep in store.
const LATENCY: c_uint = 60_000;

const PLAYBACK: c_int = 0;
const FLOAT_LE: c_int = 14;
const INTERLEAVED: c_int = 3;

pub fn run(shared: &Arc<Shared>) -> Result<(), String> {
    // SAFETY: the signatures are those of alsa/pcm.h, which are stable; `pcm`
    // is used only between a successful open and close, on this thread.
    unsafe {
        let lib = Library::new("libasound.so.2").map_err(|_| "ALSA is not installed")?;
        let missing = |e: libloading::Error| e.to_string();
        type Open = unsafe extern "C" fn(*mut Pcm, *const c_char, c_int, c_int) -> c_int;
        type SetUp = unsafe extern "C" fn(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
        type Write = unsafe extern "C" fn(Pcm, *const c_void, c_ulong) -> c_long;
        type Delay = unsafe extern "C" fn(Pcm, *mut c_long) -> c_int;
        type Recover = unsafe extern "C" fn(Pcm, c_int, c_int) -> c_int;
        type Close = unsafe extern "C" fn(Pcm) -> c_int;
        let open: Symbol<Open> = lib.get(b"snd_pcm_open\0").map_err(missing)?;
        let set_up: Symbol<SetUp> = lib.get(b"snd_pcm_set_params\0").map_err(missing)?;
        let write: Symbol<Write> = lib.get(b"snd_pcm_writei\0").map_err(missing)?;
        let delay: Symbol<Delay> = lib.get(b"snd_pcm_delay\0").map_err(missing)?;
        let recover: Symbol<Recover> = lib.get(b"snd_pcm_recover\0").map_err(missing)?;
        let close: Symbol<Close> = lib.get(b"snd_pcm_close\0").map_err(missing)?;

        let mut pcm: Pcm = std::ptr::null_mut();
        if open(&mut pcm, c"default".as_ptr(), PLAYBACK, 0) < 0 {
            return Err("there is no sound output".into());
        }
        if set_up(pcm, FLOAT_LE, INTERLEAVED, 2, RATE, 1, LATENCY) < 0 {
            close(pcm);
            return Err("the sound output does not take 48 kHz stereo".into());
        }
        let mut buffer = [[0f32; 2]; CHUNK];
        let (opened, mut written) = (Instant::now(), 0u64);
        let result = loop {
            let mut waiting: c_long = 0;
            delay(pcm, &mut waiting);
            let ahead = written as f64 / RATE as f64 - opened.elapsed().as_secs_f64();
            if waiting <= 0 && ahead > 0.02 {
                // Not a real device: nothing holds us back.
                std::thread::sleep(Duration::from_secs_f64(ahead - 0.01));
            }
            {
                let mut s = shared.lock();
                if s.idle() {
                    break Ok(());
                }
                s.fill(Instant::now(), waiting.max(0) as f64 / RATE as f64, RATE, &mut buffer);
            }
            let n = write(pcm, buffer.as_ptr().cast(), CHUNK as c_ulong);
            if n < 0 && recover(pcm, n as c_int, 1) < 0 {
                break Err("the sound output is gone".to_owned());
            }
            written += CHUNK as u64;
        };
        close(pcm);
        result
    }
}
