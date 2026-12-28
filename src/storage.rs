//! Files that keep settings, open tabs and captured traffic between starts.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::Serialize;

pub fn dir() -> PathBuf {
    crate::proxy::cert::get_cert_dir()
}

/// The folder with the traffic and the open tabs of a project. The first
/// project has no name, and its files are where they always were.
pub fn project_dir(name: &str) -> PathBuf {
    match name {
        "" => dir(),
        name => dir().join("projects").join(name),
    }
}

/// The names of the other projects.
pub fn projects() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir().join("projects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| project_name_problem(name).is_none())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

/// The name is also the one of the folder, on every system.
pub fn project_name_problem(name: &str) -> Option<&'static str> {
    const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];
    let lower = name.to_lowercase();
    let stem = lower.split('.').next().unwrap_or_default();
    let is_port = (stem.starts_with("com") || stem.starts_with("lpt"))
        && stem.len() == 4
        && stem.ends_with(|c: char| c.is_ascii_digit());
    if name.is_empty() {
        return Some("The project needs a name");
    }
    if name.len() > 100 {
        return Some("The name is too long");
    }
    if name.contains(|c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c)) {
        return Some(r#"The name cannot contain / \ : * ? " < > |"#);
    }
    let has_bad_end = name.starts_with(['.', ' ']) || name.ends_with(['.', ' ']);
    if has_bad_end || is_port || RESERVED.contains(&stem) {
        return Some("This name is not possible");
    }
    None
}

/// Deletes a project with everything in it, unless another window has it open.
pub fn delete_project(name: &str) -> io::Result<()> {
    if let Some(problem) = project_name_problem(name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, problem));
    }
    let dir = project_dir(name);
    let mut locks = vec![];
    for name in ["http_history.lock", "websocket_history.lock"] {
        // A project that was never opened has none.
        if let Ok(file) = OpenOptions::new().write(true).open(dir.join(name)) {
            lock(&file)?;
            locks.push(file);
        }
    }
    fs::remove_dir_all(dir)
}

/// Options for files that only the user may read, as they hold passwords
/// and tokens.
pub fn private(options: &mut OpenOptions) -> &mut OpenOptions {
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
    /// A file that will be written, whatever it contains now.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            saved: String::new(),
            writing: None,
            write: write_private,
        }
    }

    /// Reads the file. One that cannot be understood is set aside, so that
    /// saving does not destroy it.
    pub fn open<T: DeserializeOwned>(path: PathBuf) -> (Self, Option<T>, Option<String>) {
        let mut file = Self::new(path);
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
        if self
            .writing
            .as_ref()
            .is_some_and(|writing| !writing.is_finished())
        {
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
        let result = writing
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("the writing stopped")));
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
    Append(Arc<T>, usize),
    Replace(Vec<Arc<T>>),
    Clear,
}

/// A growing file of records, written by its own thread. Every record is
/// complete in itself, so a crash loses the last one at most.
pub struct Archive<T> {
    path: PathBuf,
    jobs: Option<Sender<Job<T>>>,
    writer: Option<JoinHandle<()>>,
    /// The unpacked size of everything in the file, as told by the caller.
    bytes: AtomicUsize,
    backlog: Backlog,
    /// Locked as long as this archive is open.
    _in_use: File,
}

/// The size of what still has to be written.
#[derive(Clone, Default)]
pub struct Backlog(Arc<AtomicUsize>);

impl Backlog {
    /// Lets the traffic wait a little when the disk cannot keep up, instead
    /// of filling the memory.
    pub fn wait(&self) {
        const MOST: usize = 64 << 20;
        let started = Instant::now();
        while self.0.load(Ordering::Relaxed) > MOST && started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Archive<T> {
    /// Opens or creates the file. Returns what it contains, and where the
    /// original was kept if not all of it could be read. Fails when another
    /// AJProxy uses it.
    pub fn open(path: PathBuf) -> io::Result<(Self, Vec<T>, Option<PathBuf>)> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let open = |path: &Path| {
            private(OpenOptions::new().read(true).write(true).create(true)).open(path)
        };
        // The file with the records can be replaced, this one stays.
        let in_use = open(&path.with_extension("lock"))?;
        lock(&in_use)?;
        // Earlier versions only lock the records.
        let mut file = open(&path)?;
        lock(&file)?;
        let content = read_records(&file)?;
        let mut kept = None;
        if content.is_damaged {
            let aside = free_name(&path);
            // Through the open file, as Windows lets nobody else read it.
            file.seek(SeekFrom::Start(0))?;
            let mut copy = private(OpenOptions::new().write(true).create_new(true)).open(&aside)?;
            io::copy(&mut file, &mut copy)?;
            kept = Some(aside);
            // Written beside the old file, so that a crash cannot harm both.
            file = rewrite(&path, &content.records)?;
        } else if content.end == 0 {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(MAGIC)?;
        } else {
            file.set_len(content.end)?;
            file.seek(SeekFrom::Start(content.end))?;
        }

        let (jobs, queue) = channel();
        let backlog = Backlog::default();
        let writer = {
            let (path, backlog) = (path.clone(), backlog.clone());
            std::thread::spawn(move || write_jobs(&path, file, &queue, &backlog))
        };
        let archive = Self {
            path,
            jobs: Some(jobs),
            writer: Some(writer),
            bytes: AtomicUsize::new(0),
            backlog,
            _in_use: in_use,
        };
        Ok((archive, content.records, kept))
    }

    pub fn append(&self, record: Arc<T>, size: usize) {
        self.bytes.fetch_add(size, Ordering::Relaxed);
        self.backlog.0.fetch_add(size, Ordering::Relaxed);
        self.send(Job::Append(record, size));
    }

    /// Replaces everything in a single step.
    pub fn replace(&self, records: Vec<Arc<T>>, size: usize) {
        self.set_size(size);
        self.send(Job::Replace(records));
    }

    /// Tells the size of the records that `open` has returned.
    pub fn set_size(&self, size: usize) {
        self.bytes.store(size, Ordering::Relaxed);
    }

    /// Whether most of the file is no longer needed.
    pub fn is_bloated(&self, needed: usize) -> bool {
        self.bytes.load(Ordering::Relaxed) > 2 * needed + (64 << 20)
    }

    pub fn backlog(&self) -> Backlog {
        self.backlog.clone()
    }

    fn send(&self, job: Job<T>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    pub fn clear(&self) {
        self.set_size(0);
        self.send(Job::Clear);
    }

    pub fn delete(self) {
        let path = self.path.clone();
        drop(self);
        #[cfg(test)]
        let _ = fs::remove_file(path.with_extension("lock"));
        let _ = fs::remove_file(path);
    }
}

fn write_jobs<T: Serialize>(path: &Path, file: File, queue: &Receiver<Job<T>>, backlog: &Backlog) {
    let mut out = BufWriter::new(file);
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
            Job::Append(record, size) => {
                let result = write_record(&mut out, &*record);
                backlog.0.fetch_sub(size, Ordering::Relaxed);
                result
            }
            Job::Replace(records) => out
                .flush()
                .and_then(|_| rewrite(path, &records))
                .map(|file| out = BufWriter::new(file)),
            Job::Clear => out.flush().and_then(|_| {
                out.get_ref().set_len(MAGIC.len() as u64)?;
                out.seek(SeekFrom::Start(MAGIC.len() as u64)).map(drop)
            }),
        });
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
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "another AJProxy is using it",
    ))
}

fn report(result: io::Result<()>) {
    if let Err(error) = result {
        crate::problems::tell("Traffic could not be saved", error);
    }
}

fn write_record(out: &mut impl Write, record: &impl Serialize) -> io::Result<()> {
    let plain = postcard::to_stdvec(record).map_err(io::Error::other)?;
    let packed = zstd::encode_all(&plain[..], 1)?;
    out.write_all(&(packed.len() as u32).to_le_bytes())?;
    out.write_all(&packed)
}

struct Content<T> {
    records: Vec<T>,
    /// Where the last complete record ends, zero if nothing is there.
    end: u64,
    /// Whether something is there that cannot be read. The last record does
    /// not count, a crash may have cut it off.
    is_damaged: bool,
}

fn read_records<T: DeserializeOwned>(file: &File) -> io::Result<Content<T>> {
    let mut input = BufReader::new(file);
    let mut content = Content {
        records: Vec::new(),
        end: 0,
        is_damaged: false,
    };
    let mut magic = Vec::new();
    input
        .by_ref()
        .take(MAGIC.len() as u64)
        .read_to_end(&mut magic)?;
    if magic != MAGIC {
        // New, cut off right at the start, or written by another version.
        content.is_damaged = !MAGIC.starts_with(&magic);
        return Ok(content);
    }
    content.end = MAGIC.len() as u64;
    let mut size = [0; 4];
    while input.read_exact(&mut size).is_ok() {
        let size = u32::from_le_bytes(size);
        let mut packed = Vec::new();
        if size <= MAX_RECORD {
            input.by_ref().take(size.into()).read_to_end(&mut packed)?;
        }
        if let Some(record) = unpack(&packed).filter(|_| packed.len() == size as usize) {
            content.records.push(record);
            content.end += 4 + u64::from(size);
            continue;
        }
        // Look for the next record that can be read.
        input.seek(SeekFrom::Start(content.end))?;
        let mut rest = Vec::new();
        input.read_to_end(&mut rest)?;
        let Some(skipped) = find_record::<T>(&rest) else {
            // A record that is complete but unreadable was not cut off.
            content.is_damaged |= size <= MAX_RECORD && packed.len() == size as usize;
            break;
        };
        content.is_damaged = true;
        content.end += skipped as u64;
        input.seek(SeekFrom::Start(content.end))?;
    }
    Ok(content)
}

fn unpack<T: DeserializeOwned>(packed: &[u8]) -> Option<T> {
    let plain = zstd::decode_all(packed).ok()?;
    postcard::from_bytes(&plain).ok()
}

/// Where the first readable record after the start of `data` begins.
fn find_record<T: DeserializeOwned>(data: &[u8]) -> Option<usize> {
    // Every packed record starts like this.
    const ZSTD: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
    memchr::memmem::find_iter(data, &ZSTD)
        .filter_map(|at| at.checked_sub(4))
        .filter(|start| *start > 0)
        .find_map(|start| {
            let size = u32::from_le_bytes(data[start..start + 4].try_into().ok()?) as usize;
            let packed = data.get(start + 4..start + 4 + size)?;
            unpack::<T>(packed).map(|_| start)
        })
}

/// Replaces the file by one with only these records.
fn rewrite(path: &Path, records: &[impl Serialize]) -> io::Result<File> {
    let temporary = path.with_extension("new");
    let _ = fs::remove_file(&temporary);
    let file =
        private(OpenOptions::new().read(true).write(true).create_new(true)).open(&temporary)?;
    lock(&file)?;
    let mut out = BufWriter::new(&file);
    out.write_all(MAGIC)?;
    records
        .iter()
        .try_for_each(|record| write_record(&mut out, record))?;
    out.flush()?;
    drop(out);
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    Ok(file)
}

/// A name beside the file that is not taken yet.
fn free_name(path: &Path) -> PathBuf {
    (1..)
        .map(|number| path.with_extension(format!("unreadable-{number}.dat")))
        .find(|name| !name.exists())
        .unwrap_or_default()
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
    fn names_of_projects_are_possible_on_every_system() {
        let long = "a".repeat(101);
        let bad = [
            "", " a", "a ", ".a", "a.", "a/b", r"a\b", "a:b", "a*", "a?", "a\"b", "<a", "a>",
            "a|b", "a\nb", "con", "NUL.txt", "Com1", "lpt9.a", &long,
        ];
        for name in bad {
            assert!(project_name_problem(name).is_some(), "{name:?}");
        }
        let good = [
            "Acme 2026",
            "a.b",
            "com",
            "com10",
            "xcom1",
            "comx",
            "console",
            "\u{fc}n\u{ef}",
            &long[1..],
        ];
        for name in good {
            assert_eq!(project_name_problem(name), None, "{name:?}");
        }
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
        let (archive, records, _) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        assert!(records.is_empty());
        assert!(
            Archive::<HttpEntry>::open(path.clone()).is_err(),
            "opened twice"
        );
        archive.append(entry(1), 1);
        archive.clear();
        archive.append(entry(2), 1);
        archive.append(entry(3), 1);
        drop(archive);

        // The computer went down in the middle of a record.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[200, 0, 0, 0, 1, 2]).unwrap();
        drop(file);
        let (archive, records, _) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        archive.append(entry(4), 1);
        drop(archive);
        assert_eq!(records.iter().map(|e| e.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(records[0].response_body, [0, 255, 2]);
        let (archive, records, _) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        assert_eq!(records.len(), 3);
        archive.delete();
        assert!(!path.exists());
    }

    #[test]
    fn one_damaged_record_does_not_take_the_others_along() {
        let entry = |id: u32| HttpEntry {
            id,
            // Not to be compressed, so that the size fills all places.
            request_body: (0..300 * id)
                .map(|n| (n * n * 7 / 5 + n * id) as u8)
                .collect(),
            ..Default::default()
        };
        let path = temporary("damaged.dat");
        let ids = |records: &[HttpEntry]| records.iter().map(|e| e.id).collect::<Vec<_>>();
        let start_of = |number: usize, data: &[u8]| {
            (1..number).fold(MAGIC.len(), |at, _| {
                at + 4 + u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize
            })
        };
        for (offset, what) in [
            (30, "the content"),
            (0, "the size"),
            (3, "the size, now huge"),
            (4, "the start"),
        ] {
            let _ = fs::remove_file(&path);
            drop(rewrite(&path, &[entry(1), entry(2), entry(3), entry(4)]).unwrap());
            let mut data = fs::read(&path).unwrap();
            let at = start_of(2, &data) + offset;
            data[at] ^= 0xFF;
            fs::write(&path, &data).unwrap();

            let (archive, records, kept) = Archive::<HttpEntry>::open(path.clone()).unwrap();
            assert_eq!(ids(&records), [1, 3, 4], "{what}");
            archive.append(Arc::new(entry(5)), 1);
            drop(archive);
            let kept = kept.unwrap();
            assert_eq!(fs::read(&kept).unwrap(), data, "the original is not there");
            fs::remove_file(kept).unwrap();
            let (archive, records, kept) = Archive::<HttpEntry>::open(path.clone()).unwrap();
            assert_eq!((ids(&records), kept), (vec![1, 3, 4, 5], None), "{what}");
            archive.delete();
        }
        // The last one is damaged as well, but not cut off.
        drop(rewrite(&path, &[entry(1), entry(2)]).unwrap());
        let mut data = fs::read(&path).unwrap();
        let at = start_of(2, &data) + 30;
        data[at] ^= 0xFF;
        fs::write(&path, &data).unwrap();
        let (archive, records, kept) = Archive::<HttpEntry>::open(path.clone()).unwrap();
        assert_eq!(ids(&records), [1]);
        fs::remove_file(kept.unwrap()).unwrap();
        archive.delete();
    }

    #[test]
    fn old_records_leave_the_file() {
        let path = temporary("replace");
        let (archive, ..) = Archive::<u64>::open(path.clone()).unwrap();
        (0..1000).for_each(|number| archive.append(Arc::new(number), 1 << 20));
        assert!(archive.is_bloated(400 << 20) && !archive.is_bloated(500 << 20));
        archive.replace((900..1000).map(Arc::new).collect(), 100 << 20);
        assert!(!archive.is_bloated(100 << 20));
        archive.append(Arc::new(1000), 1 << 20);
        // Also while the file is being replaced.
        for _ in 0..3 {
            assert!(
                Archive::<u64>::open(path.clone()).is_err(),
                "it is no longer locked"
            );
        }
        drop(archive);
        let (archive, records, _) = Archive::<u64>::open(path).unwrap();
        assert_eq!(records, (900..=1000).collect::<Vec<_>>());
        archive.delete();
    }

    #[test]
    fn a_slow_disk_lets_the_traffic_wait() {
        let backlog = Backlog(Arc::new(AtomicUsize::new(100 << 20)));
        let disk = backlog.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            disk.0.store(0, Ordering::Relaxed);
        });
        backlog.wait();
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_millis(100) && waited < Duration::from_secs(2),
            "{waited:?}"
        );
    }

    #[test]
    fn files_of_other_versions_are_kept() {
        let path = temporary("other.dat");
        for content in ["AJPROXY9 something new", "AJPROXY8 something else"] {
            fs::write(&path, content).unwrap();
            let (archive, records, kept) = Archive::<HttpEntry>::open(path.clone()).unwrap();
            assert!(records.is_empty());
            archive.delete();
            assert_eq!(fs::read_to_string(kept.unwrap()).unwrap(), content);
        }
        for number in 1..=2 {
            fs::remove_file(path.with_extension(format!("unreadable-{number}.dat"))).unwrap();
        }
        // The computer went down right after creating the file.
        fs::write(&path, "AJP").unwrap();
        let (archive, _, kept) = Archive::<HttpEntry>::open(path).unwrap();
        assert_eq!(kept, None);
        archive.delete();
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
        Archive::<u32>::open(path).unwrap().0.delete();
    }

    #[test]
    fn a_slow_or_full_disk_does_not_stop_the_program() {
        let path = temporary("slow.json");
        let (mut file, ..) = JsonFile::open::<u32>(path.clone());
        file.write = |path, data| {
            std::thread::sleep(Duration::from_millis(300));
            write_private(path, data)
        };
        let started = Instant::now();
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
