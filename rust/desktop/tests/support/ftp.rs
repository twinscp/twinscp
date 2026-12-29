//! Small loopback-only FTP fixture for reproducible failures and editor races.
//! Real TLS, SSH and recursive transfers use the Compose services.
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

#[derive(Default)]
pub struct State {
    pub data: Vec<u8>,
    pub writes: Vec<Vec<u8>>,
    pub commands: Vec<String>,
    pub refuse: bool,
    pub legacy: bool,
    pub disconnect: bool,
    pause: Option<(Sender<()>, Receiver<()>)>,
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct Site {
    stop: Arc<AtomicBool>,
    port: u16,
    state: Arc<Mutex<State>>,
    listener: Option<thread::JoinHandle<()>>,
}

impl Site {
    pub fn new() -> Self {
        let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            data: b"before".to_vec(),
            ..State::default()
        }));
        let shared = state.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let listener = thread::spawn(move || {
            let mut workers = Vec::new();
            for stream in socket.incoming() {
                let stream = stream.unwrap();
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let server = shared.clone();
                workers.push(thread::spawn(move || serve(&stream, &server)));
            }
            for w in workers {
                let _ = w.join();
            }
        });
        Self {
            stop,
            state,
            port,
            listener: Some(listener),
        }
    }
    pub fn config(&self) -> Value {
        super::worker::session("FTP", self.port)
    }
    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        lock(&self.state)
    }
    pub fn pause_upload(&self) -> (Receiver<()>, Sender<()>) {
        let (start, started) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        self.state().pause = Some((start, wait));
        (started, resume)
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        let _ = self.listener.take().unwrap().join();
    }
}

fn serve(mut stream: &TcpStream, shared: &Mutex<State>) -> io::Result<()> {
    let timeout = Some(Duration::from_secs(15));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    stream.set_nodelay(true)?;
    let mut passive = None;
    stream.write_all(b"220 Ready\r\n")?;
    for line in BufReader::new(stream).lines() {
        let line = line?;
        let (cmd, arg) = line.split_once(' ').unwrap_or((&line, ""));
        let (legacy, len) = {
            let mut s = lock(shared);
            s.commands.push(cmd.to_owned());
            if cmd == "PWD" && std::mem::take(&mut s.disconnect) {
                return Ok(());
            }
            (s.legacy, s.data.len())
        };
        let response = match cmd {
            "USER" => "331 Password",
            "PASS" => "230 Welcome",
            "PWD" => r#"257 "/""#,
            "CWD" if arg == "/missing" => "550 Missing",
            "CWD" | "TYPE" | "NOOP" => "200 OK",
            "PASV" => {
                let socket = TcpListener::bind(("127.0.0.1", 0))?;
                let [hi, lo] = socket.local_addr()?.port().to_be_bytes();
                passive = Some(socket);
                write!(stream, "227 Passive (127,0,0,1,{hi},{lo})\r\n")?;
                continue;
            }
            "MLST" | "MLSD" if legacy => {
                passive.take();
                "502 Unsupported"
            }
            "MLST" => {
                write!(
                    stream,
                    "250-Listing\r\n type=file;size={len};unix.mode=0644; {arg}\r\n250 End\r\n"
                )?;
                continue;
            }
            "RETR" | "LIST" | "MLSD" | "STOR" => {
                // The client connects before it sends its data command.
                let socket = passive.take().unwrap();
                socket.set_nonblocking(true)?;
                let (mut data, _) = socket.accept()?;
                data.set_nonblocking(false)?;
                data.set_read_timeout(timeout)?;
                data.set_write_timeout(timeout)?;
                if cmd == "STOR" && lock(shared).refuse {
                    stream.write_all(b"550 Read only\r\n")?;
                    continue;
                }
                stream.write_all(b"150 Opening\r\n")?;
                match cmd {
                    "LIST" => write!(
                        data,
                        "-rw-r--r-- 1 user group {len} Apr 01 2024 test file.txt\r\n"
                    )?,
                    "MLSD" => write!(data, "type=file;size={len}; test file.txt\r\n")?,
                    "RETR" => data.write_all(&lock(shared).data)?,
                    _ => {
                        let pause = lock(shared).pause.take();
                        if let Some((tx, rx)) = pause {
                            tx.send(()).unwrap();
                            rx.recv_timeout(Duration::from_secs(15)).unwrap();
                        }
                        let mut received = Vec::new();
                        data.read_to_end(&mut received)?;
                        let mut state = lock(shared);
                        state.data.clone_from(&received);
                        state.writes.push(received);
                    }
                }
                drop(data);
                "226 Done"
            }
            "AUTH" => "534 TLS unavailable",
            "SITE" => "502 CHMOD unavailable",
            _ => "500 Unknown",
        };
        write!(stream, "{response}\r\n")?;
    }
    Ok(())
}
