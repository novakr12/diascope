use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub struct ServerProcess {
    pub child: Child,
    addr: String,
}

impl ServerProcess {
    pub fn start(library: &Path, home: &Path) -> Self {
        Self::start_with(library, home, &["--port=0"])
    }

    pub fn start_with(library: &Path, home: &Path, options: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_diascope"))
            .args(["--serve", "--host=127.0.0.1"])
            .args(options)
            .arg("--dir")
            .arg(library)
            .env("DIASCOPE_CACHE_DIR", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_CACHE_HOME", home.join("xdg-cache"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("TZ", "CET-1CEST,M3.5.0,M10.5.0/3")
            .stdout(Stdio::piped())
            .spawn()
            .expect("start diascope");

        let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
        let addr = loop {
            let line = lines.next().expect("diascope stopped").expect("read line");
            if let Some((_, addr)) = line.split_once("serving at http://") {
                break addr.trim().to_owned();
            }
        };
        std::thread::spawn(move || lines.for_each(drop));

        let server = Self { child, addr };
        while !server.get("/api/status").contains("\"scanning\":false") {
            std::thread::sleep(Duration::from_millis(10));
        }
        server
    }

    pub fn open(&self, path: &str) -> TcpStream {
        let mut stream = TcpStream::connect(&self.addr).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(300)))
            .expect("set timeout");
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.addr
        )
        .expect("send request");
        stream
    }

    pub fn get(&self, path: &str) -> String {
        let mut raw = Vec::new();
        self.open(path).read_to_end(&mut raw).expect("read answer");
        String::from_utf8_lossy(&raw).into_owned()
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
