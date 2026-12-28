use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// A flag that is never raised, for callers that cannot cancel.
static NEVER: AtomicBool = AtomicBool::new(false);

/// Run an external command, killing it if it exceeds `timeout`.
///
/// stdout and stderr are drained by dedicated reader threads: if the parent sat
/// in a `try_wait()` loop without reading them, a child that fills the 64 KiB
/// pipe buffer (`ffmpeg`/`ffprobe` on a long stream, say) would block forever
/// and only be rescued by the timeout.
pub fn run_command_with_timeout(cmd: Command, timeout: Duration) -> io::Result<Output> {
    run_command_cancellable(cmd, timeout, &NEVER)
}

/// Run an external command, killing it if it exceeds `timeout` or as soon as
/// `cancel` is raised.
///
/// A cancelled command fails with [`io::ErrorKind::Interrupted`], which lets a
/// caller tell its own shutdown apart from a command that timed out.
pub fn run_command_cancellable(
    mut cmd: Command,
    timeout: Duration,
    cancel: &AtomicBool,
) -> io::Result<Output> {
    let deadline = Instant::now() + timeout;
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, crate::CREATE_NO_WINDOW);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());

    let status = loop {
        let waited = child.try_wait();
        if let Ok(Some(status)) = waited {
            break status;
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        if waited.is_err() || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(waited.err().unwrap_or(io::ErrorKind::TimedOut.into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    let collect = |pipe: Receiver<Vec<u8>>| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))
    };
    Ok(Output {
        status,
        stdout: collect(stdout)?,
        stderr: collect(stderr)?,
    })
}

fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buffer);
        }
        let _ = tx.send(buffer);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_missing_programs() {
        let cmd = Command::new("diascope-definitely-not-a-real-binary");
        let err = run_command_with_timeout(cmd, Duration::from_secs(5)).expect_err("no program");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    fn shell(script: &str, timeout: Duration) -> io::Result<Output> {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        run_command_with_timeout(cmd, timeout)
    }

    #[test]
    #[cfg(unix)]
    fn drains_output_larger_than_the_pipe_buffer() {
        let timeout = Duration::from_secs(20);
        let output = shell("head -c 131072 /dev/zero", timeout).expect("large stdout");
        assert!(output.status.success());
        assert_eq!(output.stdout, vec![0; 131_072]);

        let output = shell("head -c 131072 /dev/zero >&2", timeout).expect("large stderr");
        assert!(output.status.success());
        // Shells with inherited environment hooks may emit a few extra bytes on
        // startup, so only require the drain not to truncate the payload.
        assert!(output.stderr.len() >= 131_072);
    }

    #[test]
    #[cfg(unix)]
    fn stops_waiting_at_the_timeout() {
        for script in ["sleep 30", "sleep 30 & sleep 30", "sleep 30 &"] {
            let started = Instant::now();
            let err = shell(script, Duration::from_millis(150)).expect_err(script);
            assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{script}");
            assert!(started.elapsed() < Duration::from_secs(10), "{script}");
        }
    }
}
