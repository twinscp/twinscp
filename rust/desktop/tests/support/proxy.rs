//! Test the actual CONNECT, SOCKS4 and SOCKS5 frames, allowing only the
//! project's loopback Compose services and their passive data ports.
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

pub struct Proxy {
    pub ports: Arc<Mutex<Vec<u16>>>,
    ssh: Arc<Mutex<Option<TcpStream>>>,
    port: u16,
    stop: Arc<AtomicBool>,
    listener: Option<thread::JoinHandle<()>>,
}

impl Proxy {
    pub fn start(kind: &'static str, config: &mut Value) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        config["proxy"] = kind.into();
        config["proxy_host"] = "127.0.0.1".into();
        config["proxy_port"] = port.into();
        config["proxy_user"] = "user".into();
        config["proxy_password"] = "test".into();
        let ports = Arc::new(Mutex::new(Vec::new()));
        let log = ports.clone();
        let ssh = Arc::new(Mutex::new(None));
        let connection = ssh.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let server = thread::spawn(move || {
            for s in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let mut stream = s.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(15)))
                    .unwrap();
                let port = target(&mut stream, kind);
                assert!(matches!(port, 2121 | 2222 | 2990 | 30000..=30019));
                log.lock().unwrap().push(port);
                let mut upstream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                if port == 2222 {
                    *connection.lock().unwrap() = Some(stream.try_clone().unwrap());
                }
                let mut source = stream.try_clone().unwrap();
                let mut sink = upstream.try_clone().unwrap();
                thread::spawn(move || {
                    let _ = io::copy(&mut source, &mut sink);
                    let _ = sink.shutdown(Shutdown::Write);
                });
                thread::spawn(move || {
                    let _ = io::copy(&mut upstream, &mut stream);
                    let _ = stream.shutdown(Shutdown::Write);
                });
            }
        });
        Self {
            port,
            ports,
            ssh,
            stop,
            listener: Some(server),
        }
    }

    pub fn disconnect_ssh(&self) {
        let stream = self.ssh.lock().unwrap().take().unwrap();
        stream.shutdown(Shutdown::Both).unwrap();
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        let _ = self.listener.take().unwrap().join();
    }
}

fn bytes<const N: usize>(socket: &mut TcpStream) -> [u8; N] {
    let mut buffer = [0; N];
    socket.read_exact(&mut buffer).unwrap();
    buffer
}

fn target(socket: &mut TcpStream, kind: &str) -> u16 {
    match kind {
        "HTTP" => {
            let lines: Vec<_> = BufReader::new(&mut *socket)
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty())
                .collect();
            let port = lines[0]
                .strip_prefix("CONNECT 127.0.0.1:")
                .or_else(|| lines[0].strip_prefix("CONNECT wrong.invalid:"))
                .unwrap()
                .strip_suffix(" HTTP/1.1")
                .unwrap()
                .parse()
                .unwrap();
            assert!(
                lines
                    .iter()
                    .any(|s| s == "Proxy-Authorization: Basic dXNlcjp0ZXN0")
            );
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            port
        }
        "SOCKS4" => {
            assert_eq!(bytes(socket), [4, 1]);
            let port = u16::from_be_bytes(bytes(socket));
            assert_eq!(bytes(socket), [127, 0, 0, 1]);
            assert_eq!(&bytes(socket), b"user\0");
            socket.write_all(&[0, 90, 0, 0, 0, 0, 0, 0]).unwrap();
            port
        }
        "SOCKS5" => {
            assert_eq!(bytes(socket), [5, 2, 0, 2]);
            socket.write_all(&[5, 2]).unwrap();
            assert_eq!(&bytes(socket), b"\x01\x04user\x04test");
            socket.write_all(&[1, 0]).unwrap();
            assert_eq!(bytes(socket), [5, 1, 0, 1, 127, 0, 0, 1]);
            let port = u16::from_be_bytes(bytes(socket));
            socket.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();
            port
        }
        _ => panic!("unsupported fixture"),
    }
}
