//! What a program the AI names itself (`program_run`, Run any program) may not be — a
//! **safeguard, not a sandbox**.
//!
//! The program is the file found (`programs::resolve`), checked by its name without the
//! extension, any case: a tool that erases, partitions or encrypts disks, changes how the Mac
//! starts, deletes backups, changes accounts, permissions, services, scheduled jobs, the
//! system's settings, privacy or security, shuts the Mac down, wipes files, or installs
//! software — and every shell or script host (`zsh`, `bash`, `osascript`, …) and every program
//! that runs another one (`env`, `xargs`, `sudo`, …), which would get round this list. An interpreter is
//! refused when given code inline (`python -c`, `node -e`, …): a script file it runs is the
//! person's. A few everyday tools are refused only with the arguments that destroy data
//! (`git clean`, `git reset --hard`, a forced `git push`, `rsync --delete`).
//!
//! A program the **person** set up and allowed (`local_run`) is never checked here: they chose
//! it. Nothing here limits what a program does once it runs, or what is typed on the screen
//! (`screen_action`) or run through Developer access's shell (`dev_shell`, the person's other
//! switch): a list cannot be complete, which is why Run any program stays off until the person
//! turns it on.
//!
//! **Nor where the app keeps its secrets** (2026-12-15, the REST API tools' vault): an argument
//! that names a path in a fence — the Keychains folders, this app's state folder — refuses the
//! program ([`reaches`]). The tokens themselves are Keychain items only this app reads; any
//! other program asks the person first, and `security` is refused above.

use std::path::{Component, Path, PathBuf};

/// What [`reaches`] answers.
const FENCED: &str = "Wysebee Agent will not run a program the AI chooses on where this Mac keeps its keychains or Wysebee Agent's own files.";

/// Whether `hay` names `path` or something under it: `path` followed by its end or a `/`.
fn names(hay: &str, path: &str) -> bool {
    hay.match_indices(path).any(|(at, _)| matches!(hay[at + path.len()..].chars().next(), None | Some('/')))
}

/// Why the AI may not run a program whose arguments name a path in one of `fences` (resolved),
/// or None — a safeguard, not a sandbox: a script file it runs may open any path itself.
/// An argument is refused when, as it is or percent-decoded, it holds a fence's path (or, for
/// one under `home`, the path from `home`) anywhere; and it is read as a path as a program
/// would: as it is, the part after a `=` (`--file=…`), what follows a short flag (`-o…`), a
/// `file:` URL's path, `~/` the home folder, a relative one under `home` (where it runs) —
/// through links, missing targets too, and refused when they cannot be followed. Compared
/// without case, as macOS' disks are.
pub fn reaches(argv: &[String], home: &Path, fences: &[PathBuf]) -> Option<String> {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let fences: Vec<String> = fences.iter().map(|f| lower(f)).collect();
    let home_text = lower(home);
    let from_home: Vec<String> = fences.iter().filter_map(|f| f.strip_prefix(&format!("{home_text}/")).map(str::to_string)).collect();
    let inside = |p: &str| fences.iter().any(|f| p == f || p.starts_with(&format!("{f}/")));
    // Where a relative path may be read from: home (where the program runs), and each folder an
    // earlier argument names — a program may change to it (`tar -C`, `git -C`, `--directory=`).
    let mut bases = vec![home.to_path_buf()];
    for arg in argv {
        let decoded = percent_encoding::percent_decode_str(arg).decode_utf8_lossy().to_string();
        for text in [arg.to_lowercase(), decoded.to_lowercase()] {
            if fences.iter().chain(&from_home).any(|f| names(&text, f)) {
                return Some(FENCED.into());
            }
        }
        // The argument, what follows a short flag (`-o…`), and what follows each `=`, `@` or `<`
        // in it: `--file=…`, a file a program reads as `@file` or `<file` (curl's `-d`,
        // `--data-binary`, `-F name=<file`), nested too (`--form=upload=@file`).
        // Pieces of the argument, borrowed, not copied; one longer than the system opens as a
        // path is not resolved (the check above saw it whole).
        let mut words: Vec<std::borrow::Cow<str>> = vec![arg.as_str().into()];
        if arg.starts_with('-') && !arg.starts_with("--") {
            words.extend(arg.get(2..).map(Into::into));
        }
        words.extend(arg.match_indices(['=', '@', '<']).map(|(at, _)| arg[at + 1..].into()));
        words.retain(|w| w.len() <= PATH_MAX);
        for i in 0..words.len() {
            let w = &words[i];
            if let Some(rest) = w.get(..5).filter(|p| p.eq_ignore_ascii_case("file:")).map(|_| &w[5..]) {
                // file:///p, file://host/p, file:/p
                let rest = match rest.strip_prefix("//") {
                    Some(r) => r.find('/').map_or("", |at| &r[at..]),
                    None => rest,
                };
                let decoded = percent_encoding::percent_decode_str(rest).decode_utf8_lossy().into_owned();
                words.push(decoded.into());
            }
        }
        let mut folders = vec![];
        for word in words.iter().map(|w| w.as_ref()).filter(|w| !w.is_empty()) {
            for base in &bases {
                let path = match word.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    None if word == "~" => home.to_path_buf(),
                    None => base.join(word),
                };
                match resolved(&path) {
                    Some(p) if !inside(&lower(&p)) => folders.extend(Some(p).filter(|p| p.is_dir())),
                    _ => return Some(FENCED.into()),
                }
            }
        }
        for f in folders {
            if bases.len() < MAX_BASES && !bases.contains(&f) {
                bases.push(f);
            }
        }
    }
    None
}

/// The longest path the system opens, in bytes: a longer piece of an argument is not one.
const PATH_MAX: usize = 1024;

/// How many folders [`reaches`] reads later relative paths from, home included.
const MAX_BASES: usize = 64;

/// How many links one path may go through, in all (macOS' own `MAXSYMLINKS`).
const MAX_LINKS: usize = 40;

/// `path` as the system reads it, part by part: each link followed as it is met — one to what
/// is not there too (a program writing there would create its target) — so each `..` is taken
/// from where the links before it lead. None when the links cannot be followed (a loop, too
/// many, one that cannot be read).
pub(crate) fn resolved(path: &Path) -> Option<PathBuf> {
    following(path, &mut MAX_LINKS.clone())
}

/// [`resolved`], with `budget` links left to follow: one budget for the whole path, its links'
/// targets and theirs, so a chain that doubles at each link (`b -> a/../a`) ends soon.
fn following(path: &Path, budget: &mut usize) -> Option<PathBuf> {
    let mut cur = PathBuf::new();
    for c in path.components() {
        // (A `.` inside a path is dropped by `components` already.)
        if c == Component::ParentDir {
            cur.pop();
            continue;
        }
        cur.push(c);
        if std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
            *budget = budget.checked_sub(1)?;
            let target = std::fs::read_link(&cur).ok()?;
            let from = cur.parent().map(Path::to_path_buf).unwrap_or_default();
            cur = following(&from.join(target), budget)?;
        }
    }
    Some(cur)
}

/// Disks, booting, recovery and backups.
const DISK: &[&str] = &[
    "diskutil", "asr", "fdisk", "gpt", "pdisk", "newfs_apfs", "newfs_hfs", "newfs_msdos", "newfs_exfat", "fsck", "fsck_apfs", "fsck_hfs", "hdiutil", "bless", "nvram", "csrutil", "tmutil", "fdesetup", "apfs", "mkfs", "wipefs", "dd",
];
/// Shells, script hosts and programs that run another program: each would run any command,
/// and so get round this list.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "csh", "tcsh", "fish", "pwsh", "osascript", "osacompile", "automator", "shortcuts", "env", "xargs", "nohup", "nice", "renice", "timeout", "caffeinate", "arch", "script", "expect", "sudo", "su", "doas", "login", "exec", "launchctl", "at", "batch", "crontab", "find", "awk", "gawk", "sed",
];
/// The system's settings: accounts, permissions, services, privacy, security, the network,
/// power, software.
const SYSTEM: &[&str] = &[
    "defaults", "dscl", "dseditgroup", "sysadminctl", "pwpolicy", "security", "systemsetup", "networksetup", "scutil", "pmset", "spctl", "profiles", "tccutil", "softwareupdate", "installer", "pkgutil", "kextload", "kextunload", "kmutil", "chown", "chmod", "chflags", "chgrp", "xattr", "brew", "port", "mas",
];
/// Ending the session.
const POWER: &[&str] = &["shutdown", "reboot", "halt"];
/// Deleting files outright.
const WIPE: &[&str] = &["rm", "rmdir", "unlink", "srm", "shred"];
/// Interpreters, and their flags that take code inline.
const INLINE: &[(&[&str], &[&str])] = &[
    (&["python", "python3", "pythonw", "py"], &["-c"]),
    (&["node", "nodejs", "bun", "deno"], &["-e", "-p", "--eval", "--print", "eval"]),
    (&["ruby"], &["-e"]),
    (&["perl"], &["-e", "-E"]),
    (&["php"], &["-r"]),
    (&["rscript"], &["-e"]),
];

/// Why the AI may not run `exe` with `argv` on its own, or None when it may.
pub fn refusal(exe: &Path, argv: &[String]) -> Option<String> {
    // Its file name after the last `\` or `/` (on every platform), without the extension.
    let file = exe.to_string_lossy().rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase();
    let name = file.rsplit_once('.').map_or(file.as_str(), |(stem, _)| stem).to_string();
    // Without a version at its end too: `python3.12` is `python`, `pwsh7` is `pwsh`.
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let is = |list: &[&str]| list.contains(&name.as_str()) || list.contains(&base);
    let why = if is(DISK) {
        Some("it works on disks, backups or how the Mac starts")
    } else if is(SHELLS) {
        Some("it is a shell or script host, which would run any command")
    } else if is(SYSTEM) {
        Some("it changes the Mac's settings, accounts, permissions, security or software")
    } else if is(POWER) {
        Some("it would shut down or restart this Mac")
    } else if is(WIPE) {
        Some("it deletes files outright")
    } else if INLINE.iter().any(|(names, flags)| is(names) && argv.iter().any(|a| flags.contains(&a.as_str()))) {
        Some("code given inline to an interpreter is not run; run a script file instead")
    } else {
        destroys_data(&name, argv)
    };
    why.map(|why| format!("Wysebee Agent will not run '{name}' when the AI chooses it: {why}. If the person wants it, they can set it up as a program tool in Wysebee and allow it in Wysebee Agent."))
}

/// An everyday tool given the arguments that destroy data.
fn destroys_data(name: &str, argv: &[String]) -> Option<&'static str> {
    let has = |words: &[&str]| argv.iter().any(|a| words.iter().any(|w| a.eq_ignore_ascii_case(w)));
    let first = argv.first().map(|a| a.to_lowercase()).unwrap_or_default();
    match name {
        "git" if first == "clean" || (first == "reset" && has(&["--hard"])) || (first == "push" && (has(&["-f", "--force", "--force-with-lease", "--mirror", "--delete", "-d"]) || argv.iter().any(|a| a.starts_with('+')))) => Some("those git arguments throw work away"),
        "rsync" if argv.iter().any(|a| a.starts_with("--delete") || a == "--remove-source-files") => Some("those rsync arguments delete files"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(exe: &str, argv: &[&str]) -> Option<String> {
        refusal(Path::new(exe), &argv.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn no_argument_may_name_a_fenced_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let keys = home.join("Library/Keychains");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::create_dir_all(home.join("docs")).unwrap();
        std::os::unix::fs::symlink(&keys, home.join("docs/keys")).unwrap();
        std::fs::create_dir_all(keys.join("sub")).unwrap();
        std::os::unix::fs::symlink(keys.join("sub"), home.join("docs/jump")).unwrap();
        let fences = vec![keys.clone(), PathBuf::from("/Library/Keychains")];
        let says = |args: &[&str]| reaches(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), &home, &fences);
        for bad in [
            vec!["Library/Keychains/login.keychain-db"],
            vec!["~/Library/Keychains"],
            vec!["-n", "LIBRARY/keychains/x"],
            vec!["--file=~/Library/Keychains/x"],
            vec![keys.to_str().unwrap()],
            vec!["docs/../Library/./Keychains/x"],
            vec!["docs/keys/login.keychain-db"],
            // `..` after a link is the link's target's parent, not `docs`.
            vec!["docs/jump/../login.keychain-db"],
            vec!["--in=docs/jump/../../Keychains/x"],
            vec!["/Library/Keychains/System.keychain"],
            vec!["/../Library/Keychains"],
        ] {
            assert!(says(&bad).is_some_and(|w| w.contains("keychains")), "{bad:?}");
        }
        // Attached to a short flag, in a file: URL, percent-encoded.
        let state = home.join("state/state.json");
        std::fs::create_dir_all(home.join("state")).unwrap();
        let with_state = vec![keys.clone(), home.join("state")];
        std::os::unix::fs::symlink(&home, home.join("lib")).unwrap();
        let says_state = |args: &[&str]| reaches(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), &home, &with_state);
        for bad in [
            format!("-o{}", state.display()),
            "-ostate/state.json".to_string(),
            format!("file://{}", state.display()),
            format!("--url=FILE://localhost{}", state.display()),
            format!("file:{}", state.display().to_string().replace('/', "%2F")),
            "x=%7E%2FLibrary%2FKeychains%2Flogin".to_string(),
            "-Odocs/jump/../x".to_string(),
            "~/docs/jump/../x".to_string(),
            // curl reads the file after `@` or `<`, through links.
            "--data-binary=@lib/state/state.json".to_string(),
            "@lib/state/state.json".to_string(),
            "-d@lib/state/state.json".to_string(),
            "f=<lib/state/state.json".to_string(),
            "--form=upload=@lib/state/state.json".to_string(),
            "file:docs/jump/../x".to_string(),
        ] {
            assert!(says_state(&[&bad]).is_some(), "{bad}");
        }
        assert_eq!(says_state(&["file://host-only"]), None, "a file URL with no path");
        // A link to what is not there yet: a program writing through it creates its target.
        std::os::unix::fs::symlink(keys.join("new.txt"), home.join("docs/notes.txt")).unwrap();
        assert!(says(&["docs/notes.txt"]).is_some());
        // A folder named earlier may be where a later relative path is read from.
        for bad in [
            vec!["-cf", "-", "-C", "Library", "Keychains/login.keychain-db"],
            vec!["--directory=Library", "Keychains"],
            vec!["-CLibrary", "Keychains/x"],
            vec!["-C", "docs", "keys/x"],
        ] {
            assert!(says(&bad).is_some(), "{bad:?}");
        }
        assert_eq!(says(&["-C", "Library", "Preferences/x"]), None);
        assert_eq!(says(&["a=b=c", "x@y<z"]), None);
        // Folders past the limit are not taken as places to read from.
        for i in 0..MAX_BASES {
            std::fs::create_dir_all(home.join(format!("many/{i}"))).unwrap();
        }
        let many: Vec<String> = (0..MAX_BASES).map(|i| format!("many/{i}")).chain(["many/0".to_string()]).collect();
        assert_eq!(reaches(&many, &home, &fences), None);
        // A huge argument costs little: its pieces are borrowed, and the long ones not resolved.
        let started = std::time::Instant::now();
        assert_eq!(says(&["@".repeat(64 * 1024).as_str()]), None);
        assert!(says(&[format!("{}=Library/Keychains/x", "@".repeat(64 * 1024)).as_str()]).is_some());
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
        // Links that loop cannot be followed: refused.
        std::os::unix::fs::symlink(home.join("docs/b"), home.join("docs/a")).unwrap();
        std::os::unix::fs::symlink(home.join("docs/a"), home.join("docs/b")).unwrap();
        assert!(says(&["docs/a/x"]).is_some());
        for ok in [vec![], vec!["-la", "Library"], vec!["~"], vec!["docs/report.txt"], vec!["Library/KeychainsBackup"], vec!["--name="], vec!["/tmp/x"], vec!["-o", "out.txt"], vec!["file:///tmp/x"], vec!["file:/tmp/x"], vec!["~/docs/x"], vec!["-"], vec!["-d@body.json"], vec!["@"]] {
            assert_eq!(says(&ok), None, "{ok:?}");
        }
        assert_eq!(resolved(Path::new("relative/../x")), Some(PathBuf::from("x")), "a path with no root");
        // Links that double at each step: one budget for all of them, so it ends at once.
        std::fs::create_dir_all(home.join("chain/real")).unwrap();
        std::os::unix::fs::symlink(home.join("chain/real"), home.join("chain/l0")).unwrap();
        for i in 1..30 {
            std::os::unix::fs::symlink(format!("l{}/../l{}", i - 1, i - 1), home.join(format!("chain/l{i}"))).unwrap();
        }
        let started = std::time::Instant::now();
        assert_eq!(resolved(&home.join("chain/l29/x")), None);
        assert!(says(&["chain/l29/x"]).is_some(), "refused when it cannot be followed");
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "{:?}", started.elapsed());
        assert_eq!(resolved(&home.join("chain/l3/x")), Some(home.join("chain/real/x")), "a short one is followed");
    }

    #[test]
    fn dangerous_programs_are_refused_by_name_in_any_case_and_folder() {
        for exe in ["/usr/sbin/diskutil", "ASR", "tmutil", "csrutil", "nvram", "/usr/bin/hdiutil"] {
            assert!(says(exe, &[]).unwrap().contains("disks, backups or how the Mac starts"), "{exe}");
        }
        for exe in ["/bin/zsh", "bash", "/usr/bin/osascript", "/usr/bin/env", "xargs", "/usr/bin/sudo", "launchctl", "find", "/opt/homebrew/bin/fish"] {
            assert!(says(exe, &[]).unwrap().contains("shell or script host"), "{exe}");
        }
        for exe in ["defaults", "dscl", "security", "/usr/sbin/softwareupdate", "chmod", "/opt/homebrew/bin/brew", "tccutil"] {
            assert!(says(exe, &[]).unwrap().contains("settings, accounts"), "{exe}");
        }
        assert!(says("/sbin/shutdown", &["-h", "now"]).unwrap().contains("shut down"));
        assert!(says("bash5", &[]).unwrap().contains("shell or script host"), "a version at its end");
        assert!(says("/bin/rm", &["-rf", "x"]).unwrap().contains("deletes files outright"));
        let said = says("diskutil", &["eraseDisk"]).unwrap();
        assert!(said.starts_with("Wysebee Agent will not run 'diskutil' when the AI chooses it: ") && said.ends_with("allow it in Wysebee Agent."), "{said}");
    }

    #[test]
    fn interpreters_run_script_files_but_not_inline_code() {
        assert_eq!(says("python", &["tests/run.py", "-v"]), None);
        assert_eq!(says("node", &["server.js"]), None);
        for (exe, argv) in [("python", vec!["-c", "import os"]), ("py", vec!["-3", "-c", "x"]), ("node", vec!["-e", "x"]), ("node", vec!["--eval", "x"]), ("perl", vec!["-E", "x"]), ("php", vec!["-r", "x"]), ("ruby", vec!["-e", "x"]), ("Rscript", vec!["-e", "x"]), ("deno", vec!["eval", "x"]), ("python3.12", vec!["-c", "x"])] {
            assert!(says(exe, &argv).unwrap().contains("inline"), "{exe} {argv:?}");
        }
    }

    #[test]
    fn everyday_tools_are_refused_only_with_the_arguments_that_destroy_data() {
        for argv in [vec!["status"], vec!["log", "-1"], vec!["reset", "HEAD~1"], vec!["push", "origin", "main"], vec![]] {
            assert_eq!(says("git", &argv), None, "{argv:?}");
        }
        for argv in [vec!["clean", "-fdx"], vec!["reset", "--hard"], vec!["push", "--force"], vec!["push", "-f", "origin"], vec!["push", "origin", "+main"], vec!["push", "--delete", "origin", "x"]] {
            assert!(says("git", &argv).unwrap().contains("throw work away"), "{argv:?}");
        }
        assert_eq!(says("rsync", &["-a", "a/", "b/"]), None);
        assert!(says("rsync", &["-a", "--delete-after", "a/", "b/"]).unwrap().contains("delete files"));
        assert!(says("rsync", &["--remove-source-files", "a", "b"]).unwrap().contains("delete files"));
        for exe in ["sw_vers", "system_profiler", "/usr/bin/open", "whoami", "xcodebuild", "", "/usr/bin/git"] {
            assert_eq!(says(exe, &[]), None, "{exe}");
        }
    }
}
