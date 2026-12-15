//! Stage 29b (D75): Claude.app takes no `SingletonLock` on a normal start, so a running
//! profile instance is found from process arguments. Only same-uid processes whose
//! executable path is exactly the bound app executable are considered, and only their
//! argument strings are read, never their environment. Anything unclear is an error, so
//! callers refuse rather than start a second copy on the same data folder.
use super::InspectionCode;

const MAX_PROCESSES: usize = 16 * 1024;
pub(super) const MAX_ARGS: usize = 256;
pub(super) const MAX_ARG_BYTES: usize = 32 * 1024;
const DATA_DIR: &[u8] = b"--user-data-dir";

/// One process instance: its PID and start time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Instance {
    pub pid: i32,
    pub start: (u64, u64),
}

/// The process-table seam. The macOS table uses `proc_listpids`, `proc_pidinfo`,
/// `proc_pidpath` and `KERN_PROCARGS2`; tests supply invented tables.
pub(super) trait ProcessTable {
    /// Every PID with this effective uid; an incomplete list is an error.
    fn pids(&mut self) -> Result<Vec<i32>, InspectionCode>;
    /// Start time of a live same-uid process; `None` once it is gone or a zombie.
    fn start(&mut self, pid: i32) -> Result<Option<(u64, u64)>, InspectionCode>;
    /// Executable path; `None` once the process is gone.
    fn path(&mut self, pid: i32) -> Result<Option<Vec<u8>>, InspectionCode>;
    /// Argument strings only, bounded by [`parse_arguments`].
    fn arguments(&mut self, pid: i32) -> Result<Vec<Vec<u8>>, InspectionCode>;
}

/// The single instance of `executable` started with exactly `--user-data-dir=<data_dir>`.
pub(super) fn find(
    table: &mut impl ProcessTable,
    executable: &[u8],
    data_dir: &[u8],
) -> Result<Option<Instance>, InspectionCode> {
    let pids = table.pids()?;
    if pids.len() > MAX_PROCESSES {
        return Err(InspectionCode::Limit);
    }
    let mut found = None;
    for pid in pids {
        if let Some(instance) = matching(table, pid, executable, data_dir)?
            && found.replace(instance).is_some()
        {
            return Err(InspectionCode::Ambiguous);
        }
    }
    Ok(found)
}

/// `instance` is still that process, with the same executable and data folder.
pub(super) fn still(
    table: &mut impl ProcessTable,
    instance: Instance,
    executable: &[u8],
    data_dir: &[u8],
) -> Result<(), InspectionCode> {
    match matching(table, instance.pid, executable, data_dir)? {
        Some(now) if now == instance => Ok(()),
        _ => Err(InspectionCode::IdentityChanged),
    }
}

fn matching(
    table: &mut impl ProcessTable,
    pid: i32,
    executable: &[u8],
    data_dir: &[u8],
) -> Result<Option<Instance>, InspectionCode> {
    if pid <= 0 {
        return Err(InspectionCode::Malformed);
    }
    let Some(start) = table.start(pid)? else {
        return Ok(None);
    };
    if table.path(pid)?.as_deref() != Some(executable) {
        return Ok(None);
    }
    // Only now, for the bound executable alone, are the arguments read.
    let arguments = table.arguments(pid)?;
    if table.start(pid)? != Some(start) || table.path(pid)?.as_deref() != Some(executable) {
        return Err(InspectionCode::IdentityChanged);
    }
    Ok(uses_data_dir(&arguments, data_dir)?.then_some(Instance { pid, start }))
}

/// Exactly one `--user-data-dir=` argument, equal to `data_dir`. A second one, the
/// two-word form, or an empty value is unclear and refused.
fn uses_data_dir(arguments: &[Vec<u8>], data_dir: &[u8]) -> Result<bool, InspectionCode> {
    let mut found = None;
    for argument in arguments.iter().skip(1) {
        if argument.as_slice() == b"--" {
            break;
        }
        let Some(rest) = argument.strip_prefix(DATA_DIR) else {
            continue;
        };
        let Some(value) = rest.strip_prefix(b"=") else {
            return Err(InspectionCode::Malformed);
        };
        if value.is_empty() || found.replace(value == data_dir).is_some() {
            return Err(InspectionCode::Malformed);
        }
    }
    Ok(found == Some(true))
}

/// `KERN_PROCARGS2` layout: native-endian `argc`, the exec path, NUL padding, then `argc`
/// NUL-terminated strings. The environment that follows is never parsed.
pub(super) fn parse_arguments(buffer: &[u8]) -> Result<Vec<Vec<u8>>, InspectionCode> {
    let (count, mut rest) = buffer
        .split_first_chunk::<4>()
        .ok_or(InspectionCode::Truncated)?;
    let count = i32::from_ne_bytes(*count);
    if count < 1 {
        return Err(InspectionCode::Malformed);
    }
    if count as usize > MAX_ARGS {
        return Err(InspectionCode::Limit);
    }
    let path = rest
        .iter()
        .position(|b| *b == 0)
        .ok_or(InspectionCode::Truncated)?;
    rest = &rest[path..];
    let padding = rest
        .iter()
        .position(|b| *b != 0)
        .ok_or(InspectionCode::Truncated)?;
    rest = &rest[padding..];
    let mut arguments = Vec::with_capacity(count as usize);
    let mut total = 0usize;
    for _ in 0..count {
        let end = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or(InspectionCode::Truncated)?;
        total += end;
        if total > MAX_ARG_BYTES {
            return Err(InspectionCode::Limit);
        }
        arguments.push(rest[..end].to_vec());
        rest = &rest[end + 1..];
    }
    Ok(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const EXE: &[u8] = b"/Applications/Claude.app/Contents/MacOS/Claude";
    const DIR: &[u8] = b"/root/profiles/1/desktop";

    #[derive(Clone)]
    struct Entry {
        start: Option<(u64, u64)>,
        path: Option<Vec<u8>>,
        arguments: Result<Vec<Vec<u8>>, InspectionCode>,
    }
    #[derive(Default)]
    struct Table {
        pids: Option<Vec<i32>>,
        entries: BTreeMap<i32, Entry>,
        argv_reads: Vec<i32>,
        // Restart this PID after its arguments are read.
        restart: Option<i32>,
    }
    impl Table {
        fn with(mut self, pid: i32, path: &[u8], arguments: &[&[u8]]) -> Self {
            self.entries.insert(
                pid,
                Entry {
                    start: Some((pid as u64, 1)),
                    path: Some(path.to_vec()),
                    arguments: Ok(arguments.iter().map(|a| a.to_vec()).collect()),
                },
            );
            self
        }
    }
    impl ProcessTable for Table {
        fn pids(&mut self) -> Result<Vec<i32>, InspectionCode> {
            self.pids
                .clone()
                .map_or_else(|| Ok(self.entries.keys().copied().collect()), Ok)
        }
        fn start(&mut self, pid: i32) -> Result<Option<(u64, u64)>, InspectionCode> {
            Ok(self.entries.get(&pid).and_then(|e| e.start))
        }
        fn path(&mut self, pid: i32) -> Result<Option<Vec<u8>>, InspectionCode> {
            Ok(self.entries.get(&pid).and_then(|e| e.path.clone()))
        }
        fn arguments(&mut self, pid: i32) -> Result<Vec<Vec<u8>>, InspectionCode> {
            self.argv_reads.push(pid);
            let entry = self.entries.get_mut(&pid).ok_or(InspectionCode::Stale)?;
            let arguments = entry.arguments.clone();
            if self.restart == Some(pid) {
                entry.start = Some((9, 9));
            }
            arguments
        }
    }
    fn data(dir: &[u8]) -> Vec<u8> {
        [b"--user-data-dir=".as_slice(), dir].concat()
    }

    #[test]
    fn stage29b_claude_instance_none_one_two_and_others_unread() {
        let ours = data(DIR);
        let other = data(b"/root/profiles/2/desktop");
        // None: the user's own Claude, another profile, and another app with our folder.
        let mut table = Table::default()
            .with(10, EXE, &[EXE])
            .with(11, EXE, &[EXE, &other])
            .with(12, b"/usr/bin/other", &[b"other", &ours]);
        assert_eq!(find(&mut table, EXE, DIR), Ok(None));
        // Arguments are never read for a process with another executable.
        assert_eq!(table.argv_reads, [10, 11]);
        // One: found, and still the same instance on recheck.
        let mut table = table.with(13, EXE, &[EXE, b"--flag", &ours]);
        let found = find(&mut table, EXE, DIR).unwrap().unwrap();
        assert_eq!(
            found,
            Instance {
                pid: 13,
                start: (13, 1)
            }
        );
        assert_eq!(still(&mut table, found, EXE, DIR), Ok(()));
        // Two on the same folder: unclear, never a launch.
        let mut table = table.with(14, EXE, &[EXE, &ours]);
        assert_eq!(find(&mut table, EXE, DIR), Err(InspectionCode::Ambiguous));
        // A gone process is skipped; a recheck of a gone instance fails.
        let mut table = Table::default().with(13, EXE, &[EXE, &ours]);
        table.entries.get_mut(&13).unwrap().start = None;
        assert_eq!(find(&mut table, EXE, DIR), Ok(None));
        assert_eq!(
            still(&mut table, found, EXE, DIR),
            Err(InspectionCode::IdentityChanged)
        );
    }

    #[test]
    fn stage29b_claude_instance_unverifiable_cases_refuse() {
        let ours = data(DIR);
        for (arguments, code) in [
            (Err(InspectionCode::Denied), InspectionCode::Denied),
            (Err(InspectionCode::Truncated), InspectionCode::Truncated),
            (
                Ok(vec![EXE.to_vec(), ours.clone(), ours.clone()]),
                InspectionCode::Malformed,
            ),
            (
                Ok(vec![
                    EXE.to_vec(),
                    b"--user-data-dir".to_vec(),
                    DIR.to_vec(),
                ]),
                InspectionCode::Malformed,
            ),
            (
                Ok(vec![EXE.to_vec(), b"--user-data-dir=".to_vec()]),
                InspectionCode::Malformed,
            ),
        ] {
            let mut table = Table::default().with(20, EXE, &[]);
            table.entries.get_mut(&20).unwrap().arguments = arguments;
            assert_eq!(find(&mut table, EXE, DIR), Err(code));
        }
        // Changed while being read: a new start time after the arguments.
        let mut table = Table {
            restart: Some(21),
            ..Default::default()
        }
        .with(21, EXE, &[EXE, &ours]);
        assert_eq!(
            find(&mut table, EXE, DIR),
            Err(InspectionCode::IdentityChanged)
        );
        // Arguments after `--` are not switches.
        let mut table = Table::default().with(22, EXE, &[EXE, b"--", &ours]);
        assert_eq!(find(&mut table, EXE, DIR), Ok(None));
        let mut table = Table {
            pids: Some(vec![0]),
            ..Default::default()
        };
        assert_eq!(find(&mut table, EXE, DIR), Err(InspectionCode::Malformed));
        table.pids = Some(vec![1; MAX_PROCESSES + 1]);
        assert_eq!(find(&mut table, EXE, DIR), Err(InspectionCode::Limit));
    }

    #[test]
    fn stage29b_procargs_are_bounded_and_stop_before_the_environment() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/exec/path\0\0\0\0");
        buffer.extend_from_slice(b"Claude\0--user-data-dir=/d\0HOME=/never\0");
        assert_eq!(
            parse_arguments(&buffer).unwrap(),
            [b"Claude".to_vec(), b"--user-data-dir=/d".to_vec()]
        );
        assert_eq!(
            parse_arguments(&buffer[..buffer.len() - 20]),
            Err(InspectionCode::Truncated)
        );
        assert_eq!(parse_arguments(&[1, 0]), Err(InspectionCode::Truncated));
        let mut zero = 0i32.to_ne_bytes().to_vec();
        zero.extend_from_slice(b"/p\0a\0");
        assert_eq!(parse_arguments(&zero), Err(InspectionCode::Malformed));
        let mut many = (MAX_ARGS as i32 + 1).to_ne_bytes().to_vec();
        many.extend_from_slice(b"/p\0a\0");
        assert_eq!(parse_arguments(&many), Err(InspectionCode::Limit));
        let mut long = 1i32.to_ne_bytes().to_vec();
        long.extend_from_slice(b"/p\0");
        long.extend(std::iter::repeat_n(b'a', MAX_ARG_BYTES + 1));
        long.push(0);
        assert_eq!(parse_arguments(&long), Err(InspectionCode::Limit));
    }
}
