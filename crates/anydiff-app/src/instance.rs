use std::fs::TryLockError;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime};

use anydiff_core::{
    CompareOptions, DiffOptions, LinePattern, Locator, PathRules, Whitespace, parse_sides,
};
use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};

/// A comparison for a window to open in a new tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Open {
    /// Left and right, or left, base and right for a merge. Empty for the start screen.
    /// One side goes to a start screen that has no right side.
    pub sides: Vec<Locator>,
    /// The file to save a merge to.
    pub output: Option<PathBuf>,
    /// The comparison options of the command line. Without them the window uses its own.
    pub options: Option<DiffOptions>,
    /// The options of a folder comparison from the command line. Without them the defaults.
    pub compare: Option<CompareOptions>,
    /// A side that does not exist is empty, as the file of a comparison with the last commit that
    /// the commit does not have.
    pub missing_ok: bool,
    /// A path in a repository whose files with conflicts are listed, without sides.
    pub conflicts: Option<PathBuf>,
    /// When the command of a single side started.
    pub started: Option<SystemTime>,
}

/// Separates the left and the right path of a map or a pair in a word of [`compare_words`].
const PATH_PAIR: char = '\u{1e}';

/// The folder options as words such as `exclude=PATTERN` or `map=LEFT\u{1e}RIGHT`.
/// None if a pattern or path has a control character, which the words cannot hold.
pub(crate) fn compare_words(options: &CompareOptions) -> Option<Vec<String>> {
    let defaults = CompareOptions::default();
    let mut words = Vec::new();
    if !options.detect_moves {
        words.push("no-moves".to_string());
    }
    if options.threshold != defaults.threshold {
        words.push(format!("threshold={}", options.threshold));
    }
    let rules = &options.rules;
    for (name, list) in [("include", &rules.include), ("exclude", &rules.exclude)] {
        words.extend(list.iter().map(|pattern| format!("{name}={pattern}")));
    }
    for (name, list) in [("map", &rules.maps), ("pair", &rules.pairs)] {
        words.extend(
            list.iter()
                .map(|(left, right)| format!("{name}={left}{PATH_PAIR}{right}")),
        );
    }
    let plain = |word: &String| {
        word.matches(PATH_PAIR).count() <= 1
            && !word.chars().any(|c| c.is_control() && c != PATH_PAIR)
    };
    words.iter().all(plain).then_some(words)
}

/// Reads the words of [`compare_words`]. None if a word is not one of them.
pub(crate) fn compare_from_words<'a>(
    words: impl IntoIterator<Item = &'a str>,
) -> Option<CompareOptions> {
    let mut options = CompareOptions::default();
    let mut rules = PathRules::default();
    for word in words {
        let (name, value) = word.split_once('=').unwrap_or((word, ""));
        let two = || {
            value
                .split_once(PATH_PAIR)
                .map(|(left, right)| (left.to_string(), right.to_string()))
        };
        match name {
            "no-moves" => options.detect_moves = false,
            "threshold" => options.threshold = value.parse().ok()?,
            "include" => rules.include.push(value.to_string()),
            "exclude" => rules.exclude.push(value.to_string()),
            "map" => rules.maps.push(two()?),
            "pair" => rules.pairs.push(two()?),
            _ => return None,
        }
    }
    options.rules = rules;
    Some(options)
}

/// First line of a message, with the version of its format.
const HEADER: &str = "anydiff open 1";
/// First line of a message that windows of version 0.1 do not know. They refuse it, and the command
/// opens its own window.
const HEADER_2: &str = "anydiff open 2";

/// Most windows kept in the registry file.
const REGISTRY_LIMIT: usize = 16;

impl Open {
    /// The comparison as lines of `key<TAB>value`, after the header and before an empty line.
    /// None if a path or pattern has a line break or a tab.
    pub fn to_message(&self) -> Option<String> {
        let mut fields = Vec::new();
        for side in &self.sides {
            fields.push(("side", crate::start::absolute(side).to_string()));
        }
        if let Some(path) = &self.conflicts {
            let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
            fields.push(("conflicts", path.to_string_lossy().into_owned()));
        }
        if self.missing_ok {
            fields.push(("missing_ok", "true".to_string()));
        }
        if let Some(started) = self.started
            && let Ok(time) = started.duration_since(SystemTime::UNIX_EPOCH)
        {
            fields.push(("started", time.as_millis().to_string()));
        }
        if let Some(output) = &self.output {
            fields.push(("output", output.to_string_lossy().into_owned()));
        }
        if let Some(options) = &self.options {
            let whitespace = match options.whitespace {
                Whitespace::Exact => "exact",
                Whitespace::Trim => "trim",
                Whitespace::Ignore => "ignore",
            };
            fields.push(("whitespace", whitespace.to_string()));
            fields.push((
                "ignore_line_endings",
                options.ignore_line_endings.to_string(),
            ));
            fields.push(("ignore_case", options.ignore_case.to_string()));
            if let Some(pattern) = options.ignore_lines {
                fields.push(("ignore_lines", pattern.as_str().to_string()));
            }
        }
        if let Some(compare) = &self.compare {
            for word in compare_words(compare)? {
                fields.push(("compare", word));
            }
        }
        if fields
            .iter()
            .any(|(_, value)| value.contains(['\t', '\n', '\r']))
        {
            return None;
        }
        let header = match self.conflicts {
            Some(_) => HEADER_2,
            None => HEADER,
        };
        let mut message = format!("{header}\n");
        for (key, value) in fields {
            message.push_str(&format!("{key}\t{value}\n"));
        }
        message.push('\n');
        Some(message)
    }

    /// Reads the lines of [`Open::to_message`], without the empty line at the end.
    pub fn from_message(text: &str) -> Option<Open> {
        let mut lines = text.lines();
        if ![HEADER, HEADER_2].contains(&lines.next()?) {
            return None;
        }
        let mut open = Open::default();
        let mut options = DiffOptions::default();
        let mut has_options = false;
        let mut compare = Vec::new();
        let mut sides = Vec::new();
        for line in lines.filter(|line| !line.is_empty()) {
            let (key, value) = line.split_once('\t')?;
            match key {
                "side" => sides.push(value),
                "conflicts" => open.conflicts = Some(PathBuf::from(value)),
                "output" => open.output = Some(PathBuf::from(value)),
                "missing_ok" => open.missing_ok = value.parse().ok()?,
                "started" => {
                    let time = Duration::from_millis(value.parse().ok()?);
                    open.started = SystemTime::UNIX_EPOCH.checked_add(time);
                }
                "whitespace" => {
                    has_options = true;
                    options.whitespace = match value {
                        "exact" => Whitespace::Exact,
                        "trim" => Whitespace::Trim,
                        "ignore" => Whitespace::Ignore,
                        _ => return None,
                    };
                }
                "ignore_line_endings" => options.ignore_line_endings = value.parse().ok()?,
                "ignore_case" => options.ignore_case = value.parse().ok()?,
                "ignore_lines" => options.ignore_lines = Some(LinePattern::new(value).ok()?),
                "compare" => compare.push(value),
                _ => {}
            }
        }
        open.sides = parse_sides(sides);
        if open.sides.len() > 3 || (open.output.is_some() != (open.sides.len() == 3)) {
            return None;
        }
        open.options = has_options.then_some(options);
        if !compare.is_empty() {
            open.compare = Some(compare_from_words(compare)?);
        }
        Some(open)
    }
}

/// The file that lists the process ids of the windows that take comparisons,
/// the window that had the focus last first.
pub fn registry_of_user() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("anydiff").join("windows.txt"))
}

fn read_registry(file: &Path) -> Vec<u32> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect()
}

/// Writes the list to a new file and puts it in place of the old one,
/// so that a reader never sees half a list.
fn write_registry(file: &Path, ids: &[u32]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text: String = ids.iter().map(|id| format!("{id}\n")).collect();
    let temporary = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, file)
}

/// The lock that a process has from before it looks for a window until its own window takes
/// comparisons. A command that runs at the same time waits for that window, as when Explorer
/// starts one process for each selected file.
pub struct Starting {
    _file: std::fs::File,
}

/// Waits for the lock. None without a data folder, or if another process keeps it too long.
pub fn starting() -> Option<Starting> {
    starting_in(&registry_of_user()?, Duration::from_secs(10))
}

fn starting_in(registry: &Path, limit: Duration) -> Option<Starting> {
    std::fs::create_dir_all(registry.parent()?).ok()?;
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(registry.with_file_name("starting.lock"))
        .ok()?;
    let end = Instant::now() + limit;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Starting { _file: file }),
            Err(TryLockError::WouldBlock) if Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Puts `id` first in the registry file.
fn put_first(file: &Path, id: u32) {
    let mut ids = read_registry(file);
    ids.retain(|&other| other != id);
    ids.insert(0, id);
    ids.truncate(REGISTRY_LIMIT);
    let _ = write_registry(file, &ids);
}

fn remove(file: &Path, id: u32) {
    let mut ids = read_registry(file);
    let count = ids.len();
    ids.retain(|&other| other != id);
    if ids.len() != count {
        let _ = write_registry(file, &ids);
    }
}

/// The name of the named pipe or socket of the window of the process `id`.
fn socket_name(id: u32) -> std::io::Result<Name<'static>> {
    #[cfg(windows)]
    {
        use interprocess::local_socket::GenericNamespaced;
        format!("anydiff-{id}").to_ns_name::<GenericNamespaced>()
    }
    #[cfg(not(windows))]
    {
        use interprocess::local_socket::GenericFilePath;
        socket_path(id).to_fs_name::<GenericFilePath>()
    }
}

/// The socket file of the window of the process `id`. The runtime folder is private to the user.
/// macOS has none, but its temporary folder is private to the user.
#[cfg(not(windows))]
fn socket_path(id: u32) -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("anydiff-{id}.sock"))
}

/// The window of this process in the registry file, while it takes comparisons.
/// Dropping it removes the window from the file.
pub struct Registration {
    file: PathBuf,
    id: u32,
}

impl Registration {
    /// Puts this window first, as the window that had the focus last.
    pub fn put_first(&self) {
        put_first(&self.file, self.id);
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        remove(&self.file, self.id);
        #[cfg(not(windows))]
        let _ = std::fs::remove_file(socket_path(self.id));
    }
}

/// Takes the comparisons that other anydiff commands send to this window, and lists the window
/// first in the registry file. Each comparison that arrives asks `ctx` for a new frame.
pub fn listen(
    file: PathBuf,
    ctx: egui::Context,
) -> std::io::Result<(Receiver<Open>, Registration)> {
    listen_as(file, std::process::id(), move || ctx.request_repaint())
}

fn listen_as(
    file: PathBuf,
    id: u32,
    wake: impl Fn() + Send + 'static,
) -> std::io::Result<(Receiver<Open>, Registration)> {
    let options = ListenerOptions::new().name(socket_name(id)?);
    #[cfg(not(windows))]
    let options = {
        // A socket file of an old process with the same id is replaced
        options
            .try_overwrite(true)
            .max_spin_time(std::time::Duration::from_secs(1))
    };
    // Only the user can connect. interprocess sets the mode on these systems alone, and the
    // listener fails on the others, such as macOS, where the folder of the socket is private.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    let options = {
        use interprocess::os::unix::local_socket::ListenerOptionsExt;
        options.mode(0o600)
    };
    let listener = options.create_sync()?;
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("anydiff listener".to_string())
        .spawn(move || {
            for stream in listener.incoming().filter_map(Result::ok) {
                let Some(open) = receive(stream) else {
                    continue;
                };
                if sender.send(open).is_err() {
                    break;
                }
                wake();
            }
        })?;
    put_first(&file, id);
    Ok((receiver, Registration { file, id }))
}

/// Reads one message and answers `ok` if it is a comparison, or `error` if not.
fn receive(stream: Stream) -> Option<Open> {
    let mut reader = BufReader::new(stream);
    let mut text = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line == "\n" {
            break;
        }
        text.push_str(&line);
    }
    let open = Open::from_message(&text);
    let answer: &[u8] = if open.is_some() { b"ok\n" } else { b"error\n" };
    reader.get_mut().write_all(answer).ok()?;
    open
}

/// Sends a comparison to the window that had the focus last, or to the next one that answers.
/// Returns false if no window took it.
pub fn send(open: &Open) -> bool {
    match registry_of_user() {
        Some(file) => send_to(&file, open),
        None => false,
    }
}

fn send_to(file: &Path, open: &Open) -> bool {
    let Some(message) = open.to_message() else {
        return false;
    };
    let own = std::process::id();
    read_registry(file)
        .into_iter()
        .filter(|&id| id != own)
        .any(|id| send_to_window(id, &message).unwrap_or(false))
}

fn send_to_window(id: u32, message: &str) -> std::io::Result<bool> {
    allow_to_come_to_front(id);
    let stream = Stream::connect(socket_name(id)?)?;
    let mut reader = BufReader::new(stream);
    reader.get_mut().write_all(message.as_bytes())?;
    let mut answer = String::new();
    reader.read_line(&mut answer)?;
    Ok(answer == "ok\n")
}

/// Lets the window of the process `id` take the foreground, as this command may.
/// Windows lets a process take the foreground only in some cases, such as when the process
/// in the foreground allows it.
#[cfg(windows)]
fn allow_to_come_to_front(id: u32) {
    unsafe extern "system" {
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
    }
    // SAFETY: AllowSetForegroundWindow takes any process id and has no other preconditions
    unsafe {
        AllowSetForegroundWindow(id);
    }
}

#[cfg(not(windows))]
fn allow_to_come_to_front(_id: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_registry(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anydiff-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("windows.txt")
    }

    #[test]
    fn message_round_trip() {
        let open = Open {
            sides: vec![
                Locator::parse("/repo/a.txt@HEAD~1"),
                Locator::parse("/repo/base.txt"),
                Locator::parse("/repo/b.txt"),
            ],
            output: Some(PathBuf::from("/repo/out.txt")),
            conflicts: None,
            options: Some(DiffOptions {
                whitespace: Whitespace::Trim,
                ignore_line_endings: false,
                ignore_case: true,
                ignore_lines: Some(LinePattern::new("^//").unwrap()),
            }),
            compare: Some(CompareOptions {
                detect_moves: false,
                threshold: 70,
                rules: PathRules {
                    include: vec!["src/**".to_string()],
                    exclude: vec!["*.md".to_string(), "a=b".to_string()],
                    maps: vec![("Plugins/Sim".to_string(), "Sim".to_string())],
                    pairs: vec![("a.sln".to_string(), "b.sln".to_string())],
                },
                ..CompareOptions::default()
            }),
            missing_ok: true,
            started: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_234_567)),
        };
        let message = open.to_message().unwrap();
        assert!(message.ends_with("\n\n"));
        let back = Open::from_message(&message).unwrap();
        assert_eq!(back.output, open.output);
        assert_eq!(back.options, open.options);
        assert_eq!(back.compare, open.compare);
        assert_eq!(back.started, open.started);
        assert!(back.missing_ok);
        assert_eq!(back.sides.len(), 3);
        assert_eq!(back.sides[0].rev, open.sides[0].rev);

        let start = Open::default();
        assert_eq!(
            Open::from_message(&start.to_message().unwrap()),
            Some(start)
        );
    }

    #[test]
    fn bad_messages_are_refused() {
        assert_eq!(Open::from_message("hello\n"), None);
        let four = format!("{HEADER}\n{}output\t/o\n", "side\t/a\n".repeat(4));
        assert_eq!(Open::from_message(&four), None);
        let merge_without_output = format!("{HEADER}\nside\t/a\nside\t/b\nside\t/c\n");
        assert_eq!(Open::from_message(&merge_without_output), None);
        let tab = Open {
            sides: vec![Locator::parse("/a\tb"), Locator::parse("/c")],
            ..Open::default()
        };
        assert_eq!(tab.to_message(), None);
    }

    #[test]
    fn one_process_at_a_time_looks_for_a_window() {
        let file = temporary_registry("starting");
        let first = starting_in(&file, Duration::ZERO);
        assert!(first.is_some());
        assert!(starting_in(&file, Duration::from_millis(50)).is_none());
        drop(first);
        assert!(starting_in(&file, Duration::ZERO).is_some());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn registry_keeps_the_last_focused_window_first() {
        let file = temporary_registry("registry");
        put_first(&file, 10);
        put_first(&file, 20);
        put_first(&file, 10);
        assert_eq!(read_registry(&file), vec![10, 20]);
        remove(&file, 10);
        assert_eq!(read_registry(&file), vec![20]);
        for id in 0..40 {
            put_first(&file, id);
        }
        assert_eq!(read_registry(&file).len(), REGISTRY_LIMIT);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_comparison_reaches_the_window_that_listens() {
        let file = temporary_registry("send");
        // Ids that no process of this test uses, the first one without a window
        let (missing, id) = (u32::MAX - 1, u32::MAX - 2 - std::process::id() % 1000);
        let (receiver, registration) = listen_as(file.clone(), id, || {}).unwrap();
        put_first(&file, missing);
        assert_eq!(read_registry(&file), vec![missing, id]);

        let dir = file.parent().unwrap();
        let sides = vec![
            Locator::parse(&dir.join("left").to_string_lossy()),
            Locator::parse(&dir.join("right").to_string_lossy()),
        ];
        let open = Open {
            sides: sides.clone(),
            ..Open::default()
        };
        assert!(send_to(&file, &open));
        let received = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(received.sides, sides);

        drop(registration);
        assert_eq!(read_registry(&file), vec![missing]);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }
}
