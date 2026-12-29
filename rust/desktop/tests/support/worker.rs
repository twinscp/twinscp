//! Exercise the public JSON protocol in a separate, isolated process.
//! The child has a temporary home and a private editor/preview cache.
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub fn session(protocol: &str, port: u16) -> Value {
    json!({"protocol":protocol, "host":"127.0.0.1", "port":port, "user":"tester",
        "password":"twinscp", "auth":"password", "passphrase":"", "strict":true,
        "max_channels":5, "keepalive":0, "timeout":10, "tls_mode":"explicit",
        "ca_file":"", "proxy":"", "proxy_host":"", "proxy_port":1080,
        "proxy_user":"", "proxy_password":""})
}

pub struct Worker {
    child: Child,
    replies: Receiver<Value>,
    serial: u64,
    queue: VecDeque<Value>,
}

impl Worker {
    pub fn new(home: &Path, config: &Value) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_twinscp"));
        for k in ["TMP", "TEMP", "TMPDIR", "HOME", "USERPROFILE"] {
            cmd.env(k, home);
        }
        let mut child = cmd
            .env("TWINSCP_EDITOR_FIXTURE", "1")
            .arg("--transport")
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.as_mut().unwrap(), "{config}").unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, replies) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let reply = serde_json::from_str(&line.unwrap()).unwrap();
                if tx.send(reply).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            replies,
            serial: 0,
            queue: VecDeque::new(),
        }
    }

    pub fn send(&mut self, mut req: Value) -> u64 {
        self.serial += 1;
        req["id"] = self.serial.into();
        writeln!(self.child.stdin.as_mut().unwrap(), "{req}").unwrap();
        self.serial
    }

    pub fn wait_for(&mut self, accept: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.queue.iter().position(&accept) {
            return self.queue.remove(i).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let frame = self
                .replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("worker timed out or closed its pipe");
            if accept(&frame) {
                return frame;
            }
            assert_ne!(frame["event"], "error", "{frame}");
            if frame.get("progress").is_none() {
                self.queue.push_back(frame);
            }
        }
    }

    pub fn reply(&mut self, req: Value) -> Value {
        let id = self.send(req);
        self.wait_for(|v| v["id"] == id && v.get("progress").is_none())
    }

    pub fn call(&mut self, req: Value) -> Value {
        let mut frame = self.reply(req);
        assert!(frame.get("result").is_some(), "{frame}");
        frame["result"].take()
    }

    pub fn event(&mut self, name: &str) -> Value {
        self.wait_for(|v| v["event"] == name)
    }

    pub fn list(&mut self, path: &str) -> Value {
        self.call(json!({"op":"list","remote":true,"path":path,"previous":""}))
    }

    pub fn mutate(&mut self, path: &str, key: u8, names: &[&str], value: &str) {
        self.call(
            json!({"op":"mutate","remote":true,"path":path,"key":key,"names":names,"value":value}),
        );
    }

    pub fn close(&mut self) {
        self.child.stdin.take();
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "worker did not drain"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|s| s.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
