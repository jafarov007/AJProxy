//! Files that keep settings, open tabs and captured traffic between starts.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;

pub fn dir() -> PathBuf {
    crate::proxy::cert::get_cert_dir()
}

/// Options for files that only the user may read, as they hold passwords
/// and tokens.
fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

/// Creates the file with its final permissions, so that nobody else can open
/// it in between, and replaces an old one in a single step.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("new");
    let _ = fs::remove_file(&temporary);
    let mut file = private(OpenOptions::new().write(true).create_new(true)).open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

/// A JSON file that is only written when its content changed. A thread does
/// the writing, since a busy disk can take seconds.
pub struct JsonFile {
    path: PathBuf,
    saved: String,
    writing: Option<JoinHandle<io::Result<()>>>,
    write: fn(&Path, &[u8]) -> io::Result<()>,
}

impl JsonFile {
    /// Reads the file. One that cannot be understood is set aside, so that
    /// saving does not destroy it.
    pub fn open<T: DeserializeOwned>(path: PathBuf) -> (Self, Option<T>, Option<String>) {
        let mut file = Self {
            path,
            saved: String::new(),
            writing: None,
            write: write_private,
        };
        let text = match fs::read_to_string(&file.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return (file, None, None),
            Err(error) => return (file, None, Some(error.to_string())),
        };
        match serde_json::from_str(&text) {
            Ok(value) => {
                file.saved = text;
                (file, Some(value), None)
            }
            Err(error) => {
                let aside = file.path.with_extension("broken.json");
                let _ = fs::rename(&file.path, &aside);
                let message = format!("{error}. The file was kept as {}", aside.display());
                (file, None, Some(message))
            }
        }
    }

    /// Starts to write. If the last writing is not done yet, this one has to
    /// wait for the next call. Problems are also told by the next call.
    pub fn save(&mut self, value: &impl Serialize) -> io::Result<()> {
        if self.writing.as_ref().is_some_and(|writing| !writing.is_finished()) {
            return Ok(());
        }
        self.finish()?;
        let text = serde_json::to_string_pretty(value)?;
        if text != self.saved {
            self.saved.clone_from(&text);
            let (path, write) = (self.path.clone(), self.write);
            self.writing = Some(std::thread::spawn(move || write(&path, text.as_bytes())));
        }
        Ok(())
    }

    /// Waits until everything is on the disk.
    pub fn finish(&mut self) -> io::Result<()> {
        let Some(writing) = self.writing.take() else {
            return Ok(());
        };
        let result = writing.join().unwrap_or_else(|_| Err(io::Error::other("the writing stopped")));
        if result.is_err() {
            // Try again with the next call.
            self.saved.clear();
        }
        result
    }

    pub fn delete(&mut self) {
        let _ = self.finish();
        let _ = fs::remove_file(&self.path);
        self.saved.clear();
    }
}

/// Name of the format, followed by its version. Change the version together
/// with the stored types.
const MAGIC: &[u8; 8] = b"AJPROXY1";
const MAX_RECORD: u32 = 1 << 30;

enum Job<T> {
    Append(Arc<T>),
    Clear,
}

/// A growing file of records, written by its own thread. Every record is
/// complete in itself, so a crash loses the last one at most.
pub struct Archive<T> {
    path: PathBuf,
    jobs: Option<Sender<Job<T>>>,
    writer: Option<JoinHandle<()>>,
}

impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Archive<T> {
    /// Opens or creates the file and returns what it contains. Fails when
    /// another AJProxy uses it.
    pub fn open(path: PathBuf) -> io::Result<(Self, Vec<T>)> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file =
            private(OpenOptions::new().read(true).write(true).create(true)).open(&path)?;
        lock(&file)?;
        let (records, end) = read_records(&file)?;
        if end == 0 {
            // New, or written by another version.
            if file.metadata()?.len() > 0 {
                fs::copy(&path, path.with_extension("old"))?;
            }
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(MAGIC)?;
        } else {
            file.set_len(end)?;
            file.seek(SeekFrom::Start(end))?;
        }

        let (jobs, queue) = channel();
        let writer = std::thread::spawn(move || {
            let mut out = BufWriter::new(&file);
            loop {
                // Write to the disk whenever there is nothing left to do.
                let job = match queue.try_recv() {
                    Ok(job) => job,
                    Err(_) => {
                        report(out.flush());
                        match queue.recv() {
                            Ok(job) => job,
                            Err(_) => return,
                        }
                    }
                };
                report(match job {
                    Job::Append(record) => write_record(&mut out, &*record),
                    Job::Clear => out.flush().and_then(|_| {
                        file.set_len(MAGIC.len() as u64)?;
                        out.seek(SeekFrom::Start(MAGIC.len() as u64)).map(drop)
                    }),
                });
            }
        });
        Ok((
            Self {
                path,
                jobs: Some(jobs),
                writer: Some(writer),
            },
            records,
        ))
    }

    pub fn append(&self, record: Arc<T>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Append(record));
        }
    }

    pub fn clear(&self) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Clear);
        }
    }

    pub fn delete(self) {
        let path = self.path.clone();
        drop(self);
        let _ = fs::remove_file(path);
    }
}

impl<T> Drop for Archive<T> {
    /// Waits until everything is written.
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// A program that starts at this moment holds a copy of every open file until
/// it runs, and with it the lock of an archive that was just closed. So a
/// lock counts as taken only when it stays.
fn lock(file: &File) -> io::Result<()> {
    for _ in 0..30 {
        if file.try_lock().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(io::Error::new(io::ErrorKind::WouldBlock, "another AJProxy is using it"))
}

fn report(result: io::Result<()>) {
    if let Err(error) = result {
        eprintln!("[AJProxy] Could not save traffic: {error}");
    }
}

fn write_record(out: &mut impl Write, record: &impl Serialize) -> io::Result<()> {
    let plain = postcard::to_stdvec(record).map_err(io::Error::other)?;
    let packed = zstd::encode_all(&plain[..], 1)?;
    out.write_all(&(packed.len() as u32).to_le_bytes())?;
    out.write_all(&packed)
}

/// Returns the records and where the last complete one ends, zero if this is
/// not a file of this version.
fn read_records<T: DeserializeOwned>(file: &File) -> io::Result<(Vec<T>, u64)> {
    let mut input = BufReader::new(file);
    let mut magic = [0; MAGIC.len()];
    if input.read_exact(&mut magic).is_err() || magic != *MAGIC {
        return Ok((Vec::new(), 0));
    }
    let mut records = Vec::new();
    let mut end = MAGIC.len() as u64;
    let mut size = [0; 4];
    while input.read_exact(&mut size).is_ok() {
        let size = u32::from_le_bytes(size);
        let mut packed = Vec::new();
        input.by_ref().take(size.into()).read_to_end(&mut packed)?;
        if size > MAX_RECORD || packed.len() < size as usize {
            break;
        }
        let record = zstd::decode_all(&packed[..])
            .ok()
            .and_then(|plain| postcard::from_bytes(&plain).ok());
        let Some(record) = record else { break };
        records.push(record);
        end += 4 + u64::from(size);
    }
    Ok((records, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::HttpEntry;

    fn temporary(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ajproxy-{}-{name}", std::process::id()));
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn traffic_survives_restarts_and_crashes() {
        let path = temporary("history");
        let entry = |id: u32| {
            Arc::new(HttpEntry {
                id,
                response_body: vec![0, 255, id as u8],
                ..Default::default()
            })
        };
        let (archive, records) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        assert!(records.is_empty());
        assert!(
            Archive::<HttpEntry>::open(path.clone()).is_err(),
            "opened twice"
        );
        archive.append(entry(1));
        archive.clear();
        archive.append(entry(2));
        archive.append(entry(3));
        drop(archive);

        // The computer went down in the middle of a record.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[200, 0, 0, 0, 1, 2]).unwrap();
        drop(file);
        let (archive, records) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        archive.append(entry(4));
        drop(archive);
        assert_eq!(records.iter().map(|e| e.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(records[0].response_body, [0, 255, 2]);
        let (archive, records) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        assert_eq!(records.len(), 3);
        archive.delete();
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn starting_programs_does_not_block_the_archive() {
        let path = temporary("lock");
        std::thread::scope(|scope| {
            let programs = scope.spawn(|| {
                for _ in 0..200 {
                    std::process::Command::new("true").status().unwrap();
                }
            });
            while !programs.is_finished() {
                drop(Archive::<u32>::open(path.clone()).unwrap());
            }
        });
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_slow_or_full_disk_does_not_stop_the_program() {
        let path = temporary("slow.json");
        let (mut file, ..) = JsonFile::open::<u32>(path.clone());
        file.write = |path, data| {
            std::thread::sleep(Duration::from_millis(300));
            write_private(path, data)
        };
        let started = std::time::Instant::now();
        file.save(&1).unwrap();
        file.save(&2).unwrap();
        assert!(started.elapsed() < Duration::from_millis(150));
        file.finish().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "1");
        file.save(&2).unwrap();
        file.finish().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "2");

        file.write = |_, _| Err(io::Error::other("no space left"));
        file.save(&3).unwrap();
        while !file.writing.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        assert!(file.save(&3).unwrap_err().to_string().contains("no space"));
        file.write = write_private;
        file.save(&3).unwrap();
        file.delete();
        assert!(!path.exists());
    }

    #[test]
    fn unreadable_settings_are_kept() {
        let path = temporary("settings.json");
        fs::write(&path, "{broken").unwrap();
        let (mut file, value, error) = JsonFile::open::<Vec<u32>>(path.clone());
        assert!(value.is_none());
        assert!(error.unwrap().contains("kept as"));
        file.save(&vec![1, 2]).unwrap();
        file.finish().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(JsonFile::open::<Vec<u32>>(path.clone()).1, Some(vec![1, 2]));
        assert_eq!(
            fs::read_to_string(path.with_extension("broken.json")).unwrap(),
            "{broken"
        );
        fs::remove_file(path.with_extension("broken.json")).unwrap();
        fs::remove_file(path).unwrap();
    }
}
