#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-crash-report — query systemd-coredump reports.
//!
//! usage: sigmaos-crash-report <command>
//!   list [match]         list coredumps (optional journal match)
//!   info <match>         detailed info for a dump
//!   dump <match>         raw corefile bytes to stdout
//!   exe <substr>         crashes for an executable
//!   summary              aggregate statistics

use std::process::ExitCode;

use application_crash_reporting::CrashReporter;

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-crash-report: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-crash-report <command>\n\
         \n\
         commands:\n\
         \x20 list [match]\n\
         \x20 info <match>\n\
         \x20 dump <match>\n\
         \x20 exe <substr>\n\
         \x20 summary";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help();
    }
    let reporter = CrashReporter::new();
    let Some(cmd) = args.first().map(String::as_str) else {
        usage()
    };
    let rest = &args[1..];

    match cmd {
        "list" => {
            let res = match rest.first() {
                Some(m) => reporter.list_matching(m),
                None => reporter.list(),
            };
            match res {
                Ok(entries) => {
                    for e in &entries {
                        println!(
                            "{}\t{}\t{}\t{}\t{}\t{}",
                            e.time,
                            e.pid,
                            e.signal,
                            e.exe,
                            e.size,
                            if e.has_corefile() { "core" } else { "missing" }
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "info" => match rest.first() {
            Some(m) => match reporter.info(m) {
                Ok(t) => {
                    print!("{t}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            },
            None => usage(),
        },
        "dump" => match rest.first() {
            Some(m) => match reporter.dump(m) {
                Ok(bytes) => {
                    use std::io::Write;
                    let _ = std::io::stdout().write_all(&bytes);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            },
            None => usage(),
        },
        "exe" => {
            let Some(substr) = rest.first() else { usage() };
            match reporter.crashes_for_exe(substr) {
                Ok(entries) => {
                    for e in &entries {
                        println!("{}\t{}\t{}\t{}", e.time, e.pid, e.signal, e.exe);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "summary" => match reporter.summary() {
            Ok(s) => {
                println!("total: {}", s.total);
                println!("unique executables: {}", s.unique_exes);
                if let Some(t) = &s.most_recent {
                    println!("most recent: {t}");
                }
                for (sig, n) in &s.by_signal {
                    println!("{sig}: {n}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        _ => usage(),
    }
}
