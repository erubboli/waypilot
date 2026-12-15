use super::GroundingError;
use std::io::{self, Read, Write};
use std::process::{Command, Output, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

/// One cancellation flag shared by capture and all OCR tiles of a request.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn check(&self) -> Result<(), GroundingError> {
        if self.0.load(Ordering::Acquire) {
            Err(GroundingError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(super) fn run(
        &self,
        command: &mut Command,
        input: Option<&[u8]>,
        failure: fn(String) -> GroundingError,
    ) -> Result<Output, GroundingError> {
        self.check()?;
        let result = self.communicate(command, input);
        self.check()?;
        result.map_err(|err| failure(err.to_string()))
    }

    fn communicate(&self, command: &mut Command, input: Option<&[u8]>) -> io::Result<Output> {
        let mut child = command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // Drain both pipes concurrently: a blocked read or write must not prevent
        // the supervisor from killing and reaping the child on cancellation.
        thread::scope(|scope| {
            let stdout = child.stdout.take().unwrap();
            let stderr = child.stderr.take().unwrap();
            let out = scope.spawn(move || read_all(stdout));
            let err = scope.spawn(move || read_all(stderr));
            let writer = child
                .stdin
                .take()
                .zip(input)
                .map(|(mut stdin, bytes)| scope.spawn(move || stdin.write_all(bytes)));
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) if self.check().is_ok() => thread::sleep(Duration::from_millis(3)),
                    result => {
                        let _ = child.kill();
                        let status = child.wait()?;
                        result?;
                        break status;
                    }
                }
            };
            if let Some(writer) = writer {
                let written = writer.join().unwrap();
                if status.success() {
                    written?;
                }
            }
            Ok(Output {
                status,
                stdout: out.join().unwrap()?,
                stderr: err.join().unwrap()?,
            })
        })
    }
}

fn read_all(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_before_spawn() {
        let token = Cancellation::default();
        token.cancel();
        assert!(matches!(
            token.run(
                &mut Command::new("nonexistent"),
                None,
                GroundingError::CaptureFailed
            ),
            Err(GroundingError::Cancelled)
        ));
    }

    #[test]
    fn interrupts_blocked_child_and_writer() {
        let token = Cancellation::default();
        let worker = token.clone();
        let handle = thread::spawn(move || {
            worker.run(
                Command::new("sleep").arg("5"),
                Some(&vec![0; 2_000_000]),
                GroundingError::OcrFailed,
            )
        });
        thread::sleep(Duration::from_millis(50));
        let start = std::time::Instant::now();
        token.cancel();
        assert!(matches!(
            handle.join().unwrap(),
            Err(GroundingError::Cancelled)
        ));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn drains_large_pipes() {
        let bytes = vec![42; 2_000_000];
        let output = Cancellation::default()
            .run(
                &mut Command::new("cat"),
                Some(&bytes),
                GroundingError::OcrFailed,
            )
            .unwrap();
        assert_eq!(output.stdout, bytes);
    }
}
