//! The connection between the window and the helper that an AI app starts.
//!
//! The window listens on this computer only. Where, and the password that
//! goes with it, is in a file that only the user can read. Each call has a
//! connection of its own: one line of JSON there, one line back.

use super::actions::Job;
use anima_core::api::Found;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

/// How long the window may take before it counts as busy.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long a call waits for something that takes a while. AI apps give up
/// after a minute.
const WAIT: Duration = Duration::from_secs(40);
const LONGEST: u64 = 8 << 20;
const MOST_AT_ONCE: usize = 16;

/// Where the window can be reached.
#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    token: String,
    pid: u32,
}

fn address_file(dir: &Path) -> PathBuf {
    dir.join("link.json")
}

#[derive(Serialize, Deserialize)]
struct Request {
    token: String,
    client: String,
    tool: String,
    args: Value,
}

/// What the AI app gets to see.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Reply {
    pub text: String,
    /// PNG or JPEG files in Base64.
    #[serde(default)]
    pub pictures: Vec<String>,
    #[serde(default)]
    pub failed: bool,
}

impl Reply {
    pub fn error(text: impl Into<String>) -> Reply {
        Reply { text: text.into(), pictures: Vec::new(), failed: true }
    }

    pub fn new(r: Result<Found, String>) -> Reply {
        match r {
            Ok(f) => {
                let pictures = f.pictures.iter().map(|p| base64::prelude::BASE64_STANDARD.encode(p)).collect();
                Reply { text: f.value.to_string(), pictures, failed: false }
            }
            Err(e) => Reply::error(e),
        }
    }
}

pub enum Answer {
    Now(Result<Found, String>),
    /// It has been started, and can be waited for.
    Later(Arc<Job>),
}

/// Something an AI app wants done.
pub struct Call {
    pub client: String,
    pub tool: String,
    pub args: Value,
    reply: Sender<Answer>,
    /// Either the window has started with it, or nobody waits for it any more.
    taken: Arc<AtomicBool>,
}

impl Call {
    /// False if it is too late to begin with it.
    pub fn take(&self) -> bool {
        !self.taken.swap(true, Ordering::SeqCst)
    }
    pub fn answer(self, r: Answer) {
        let _ = self.reply.send(r);
    }
}

/// The end in the window.
pub struct Link {
    dir: PathBuf,
    address: Address,
    closed: Arc<AtomicBool>,
}

impl Link {
    /// `dir` is where the helper looks for the address.
    pub fn open(dir: PathBuf, tx: Sender<Call>, wake: impl Fn() + Send + Sync + 'static) -> Result<Link, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|e| e.to_string())?;
        let token: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let link = Link {
            dir,
            address: Address { port, token: token.clone(), pid: std::process::id() },
            closed: Arc::new(AtomicBool::new(false)),
        };
        let (closed, wake, open) = (link.closed.clone(), Arc::new(wake), Arc::new(AtomicUsize::new(0)));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if closed.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if open.fetch_add(1, Ordering::SeqCst) >= MOST_AT_ONCE {
                    open.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (token, tx, wake, open) = (token.clone(), tx.clone(), wake.clone(), open.clone());
                std::thread::spawn(move || {
                    if let Err(e) = serve(stream, &token, &tx, &*wake) {
                        log::debug!("call from an AI app: {e}");
                    }
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        link.announce()?;
        Ok(link)
    }

    /// Writes down where this window is. Of several, the one that was used
    /// last counts.
    pub fn announce(&self) -> Result<(), String> {
        let path = address_file(&self.dir);
        let data = serde_json::to_vec(&self.address).expect("plain data");
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            // Another name first, so that nobody ever reads half of it.
            let new = path.with_extension(format!("{}.tmp", std::process::id()));
            let _ = std::fs::remove_file(&new);
            let mut how = std::fs::OpenOptions::new();
            how.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
            how.open(&new)?.write_all(&data)?;
            std::fs::rename(&new, &path)
        };
        write().map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // It is waiting for somebody to call.
        let _ = TcpStream::connect_timeout(&here(self.address.port), Duration::from_millis(200));
        if read_address(&self.dir).is_some_and(|a| a.token == self.address.token) {
            let _ = std::fs::remove_file(address_file(&self.dir));
        }
    }
}

fn here(port: u16) -> SocketAddr {
    (Ipv4Addr::LOCALHOST, port).into()
}

fn read_address(dir: &Path) -> Option<Address> {
    serde_json::from_slice(&std::fs::read(address_file(dir)).ok()?).ok()
}

/// Takes the same time whatever is different.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// Answers one call.
fn serve(stream: TcpStream, token: &str, tx: &Sender<Call>, wake: &dyn Fn()) -> Result<(), String> {
    let fail = |e: std::io::Error| e.to_string();
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(fail)?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(fail)?;
    let mut line = Vec::new();
    BufReader::new((&stream).take(LONGEST)).read_until(b'\n', &mut line).map_err(fail)?;
    let r: Request = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
    if !same(&r.token, token) {
        return Err("wrong password".into());
    }
    let (reply, answer) = channel();
    let taken = Arc::new(AtomicBool::new(false));
    tx.send(Call { client: r.client, tool: r.tool, args: r.args, reply, taken: taken.clone() })
        .map_err(|e| e.to_string())?;
    wake();
    let answer = match answer.recv_timeout(PATIENCE) {
        // Started just now: this will not be long.
        Err(RecvTimeoutError::Timeout) if taken.swap(true, Ordering::SeqCst) => answer.recv_timeout(WAIT),
        a => a,
    };
    let reply = match answer {
        Ok(Answer::Now(r)) => Reply::new(r),
        Ok(Answer::Later(job)) => Reply::new(job.wait(WAIT)),
        Err(_) => Reply::error("The user is busy in Anima just now, so nothing was done. Try again in a moment."),
    };
    let mut out = serde_json::to_vec(&reply).map_err(|e| e.to_string())?;
    out.push(b'\n');
    (&stream).write_all(&out).map_err(fail)
}

/// The other end: has something done by the window that is open.
pub fn call(dir: &Path, client: &str, tool: &str, args: Value) -> Reply {
    const CLOSED: &str = "Anima is not open, or its switch for AI apps is off. Ask the user to open Anima and to turn \
                          it on under Help, Connect AI apps. Then try again.";
    let Some(a) = read_address(dir) else { return Reply::error(CLOSED) };
    let Ok(stream) = TcpStream::connect_timeout(&here(a.port), Duration::from_secs(2)) else {
        return Reply::error(CLOSED);
    };
    let talk = || -> std::io::Result<Reply> {
        stream.set_read_timeout(Some(PATIENCE + WAIT + WAIT))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let r = Request { token: a.token, client: client.into(), tool: tool.into(), args };
        let mut out = serde_json::to_vec(&json!(r))?;
        out.push(b'\n');
        (&stream).write_all(&out)?;
        let mut line = Vec::new();
        BufReader::new(&stream).read_until(b'\n', &mut line)?;
        Ok(serde_json::from_slice(&line)?)
    };
    talk().unwrap_or_else(|e| Reply::error(format!("Anima did not answer ({e}). Is it still open?")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that answers everything with what it was asked.
    fn window(dir: &Path) -> (Link, std::thread::JoinHandle<()>) {
        let (tx, rx) = channel::<Call>();
        let link = Link::open(dir.into(), tx, || {}).unwrap();
        let answers = std::thread::spawn(move || {
            for c in rx {
                assert!(c.take());
                let r = match c.tool.as_str() {
                    "fail" => Err("no".into()),
                    _ => Ok(Found { value: json!([c.client, c.tool, c.args]), pictures: vec![vec![1, 2, 3]] }),
                };
                c.answer(Answer::Now(r));
            }
        });
        (link, answers)
    }

    #[test]
    fn calls_get_through_with_the_password_only() {
        let home = std::env::temp_dir().join(format!("anima-link-{}", std::process::id()));
        assert!(call(&home, "Test", "look", json!({})).text.contains("not open"));
        let (link, _) = window(&home);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(address_file(&home)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let r = call(&home, "Test", "look", json!({ "a": 1 }));
        assert_eq!((r.text.as_str(), r.pictures.len(), r.failed), (r#"["Test","look",{"a":1}]"#, 1, false));
        assert_eq!(call(&home, "Test", "fail", json!({})), Reply::error("no"));
        // Neither other programs nor web pages get anything.
        for said in [
            r#"{"token":"0000","client":"x","tool":"look","args":{}}"#.to_owned() + "\n",
            "POST / HTTP/1.1\r\nHost: localhost\r\n\r\n".to_owned(),
        ] {
            let mut s = TcpStream::connect(here(link.address.port)).unwrap();
            s.write_all(said.as_bytes()).unwrap();
            let mut got = Vec::new();
            let _ = s.read_to_end(&mut got);
            assert!(got.is_empty());
        }
        let port = link.address.port;
        drop(link);
        assert!(!address_file(&home).exists());
        assert!(call(&home, "Test", "look", json!({})).failed);
        // The listener stops a moment later.
        let gone = || TcpStream::connect_timeout(&here(port), Duration::from_millis(300)).is_err();
        let soon = |_| {
            std::thread::sleep(Duration::from_millis(20));
            gone()
        };
        assert!((0..100).any(soon));
        let _ = std::fs::remove_dir_all(home);
    }
}
