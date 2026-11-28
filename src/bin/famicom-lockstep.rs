// SPDX-License-Identifier: MIT
//! The lockstep gate's Rust side without Python: run each case of a case
//! table on this board (`famicom-trace`) and compare its trace with the
//! reference's cached one, line for line. scripts/lockstep.py does the same
//! with `--reference-cache`, and also runs the reference when a trace is not
//! cached; here a case without a cached trace fails, loudly.
//!
//!     famicom-lockstep --cases TSV (--cache DIR | --oracle BIN) [--observable]
//!                      [--jobs N] [--trace BIN] [--only TEXT]
//!
//! Turbo's gate (docs/observable-contract.md): `--observable` compares only what
//! software and the player can see, leaving out each line's PPU-internal `v`, `t`
//! and `st` (the PPU's v, t and status registers: internal state, read by software
//! only through $2002, which the bus CRC already holds); `--oracle BIN` runs BIN
//! (famicom-rust-fast's famicom-trace, scripts/turbo-gate.sh builds it) on each
//! case for the reference instead of reading a cached trace, so no Python and no
//! cache are needed. On the Linux machine `--cache` with `--observable` judges turbo
//! against the reference's cached traces directly.
//!
//! A case is `name<TAB>slices<TAB>rom<TAB>arguments`; `$NES_TEST_ROMS`,
//! `$NES_DUMPS`, `$NES_AFTERMARKET`, `$FDS_DUMPS`, `$VS_IMAGES_DIR`, `$INPUTS`, `$PROBES` and `$NES_AUDIO_TESTS` are
//! taken from the environment, with lockstep.py's defaults (the test ROMs at
//! the reference checkout of a famicom-rust beside this one; the dumps in
//! No-Intro's sets under `$NO_INTRO_DIR`, a case reported MISSING without it). The cached trace is `DIR/<name>.<slices>.ref`, the name with
//! every run of other characters than `A-Za-z0-9._-` made one `_`, as
//! lockstep.py names it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
/// No-Intro's NES set, under `$NO_INTRO_DIR`.
const NES: &str = "Nintendo - Nintendo Entertainment System (Headered)";
/// The dump folders, which default to No-Intro's sets under `$NO_INTRO_DIR`,
/// and the Vs. System's and the PlayChoice-10's images (no default: the reference's
/// scripts/vs_images.py and pc10_images.py assemble them from MAME's sets, outside
/// the repository).
const DUMP_VARS: [&str; 5] = [
    "NES_DUMPS",
    "NES_AFTERMARKET",
    "FDS_DUMPS",
    "VS_IMAGES_DIR",
    "PC10_IMAGES_DIR",
];

struct Case {
    name: String,
    slices: u64,
    rom: String,
    args: Vec<String>,
}

fn safe(name: &str) -> String {
    let mut out = String::new();
    let mut run = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            run = false;
        } else if !run {
            out.push('_');
            run = true;
        }
    }
    out
}

/// A trace line without the PPU-internal fields: every run `v X t Y st Z` (the
/// PPU's v, t and status, written together on every side of every line format)
/// is left out; everything else stays, the PlayChoice-10 Z80's own `t` (its
/// T-states) included.
fn observable(line: &str) -> String {
    let tokens: Vec<&str> = line.split(' ').collect();
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i] == "v" && i + 5 < tokens.len() && tokens[i + 2] == "t" && tokens[i + 4] == "st"
        {
            i += 6;
            continue;
        }
        out.push(tokens[i]);
        i += 1;
    }
    out.join(" ")
}

/// Runs a trace binary on a case into `out` (under `nice` where there is one).
fn run_trace(trace: &Path, case: &Case, out: &Path) -> Result<(), String> {
    let mut command = if cfg!(unix) {
        let mut c = Command::new("nice");
        c.arg(trace);
        c
    } else {
        Command::new(trace)
    };
    let run = command
        .arg(&case.rom)
        .arg("--slices")
        .arg(case.slices.to_string())
        .args(&case.args)
        .arg("--out")
        .arg(out)
        .output()
        .map_err(|e| format!("{}: {e}", trace.display()))?;
    if !run.status.success() {
        let err = String::from_utf8_lossy(&run.stderr);
        return Err(format!(
            "{} failed: {}",
            trace.display(),
            &err[err.len().saturating_sub(300)..]
        ));
    }
    Ok(())
}

fn cases(table: &Path) -> Vec<Case> {
    let no_intro = std::env::var("NO_INTRO_DIR").ok();
    let set = |folder: &str| no_intro.as_ref().map(|base| format!("{base}/{folder}"));
    let vars: Vec<(String, Option<String>)> = [
        (
            "NES_TEST_ROMS",
            Some(format!(
                "{ROOT}/../famicom-rust/external/famicom-python/tests/test_roms"
            )),
        ),
        ("NES_DUMPS", set(NES)),
        ("NES_AFTERMARKET", set(&format!("{NES} (Aftermarket)"))),
        (
            "FDS_DUMPS",
            set("Nintendo - Family Computer Disk System (FDS)"),
        ),
        ("INPUTS", Some(format!("{ROOT}/scripts/inputs"))),
        ("VS_IMAGES_DIR", None),
        ("PC10_IMAGES_DIR", None),
        ("PROBES", Some(format!("{ROOT}/external/probes"))),
        // rainwarrior's nes-audio-tests, prebuilt: the reference's fetched
        // reference/src/nes-audio-tests/build, copied under FAMICOM_REFERENCE.
        (
            "NES_AUDIO_TESTS",
            Some(format!(
                "{}/reference/src/nes-audio-tests/build",
                std::env::var("FAMICOM_REFERENCE")
                    .unwrap_or_else(|_| format!("{ROOT}/external/reference"))
            )),
        ),
    ]
    .into_iter()
    .map(|(k, d)| (format!("${k}"), std::env::var(k).ok().or(d)))
    .collect();
    // A variable with no value stays as `$NAME`; its case is reported MISSING.
    let expand = |text: &str| {
        vars.iter().fold(text.to_owned(), |t, (k, v)| match v {
            Some(v) => t.replace(k.as_str(), v),
            None => t,
        })
    };
    let text =
        std::fs::read_to_string(table).unwrap_or_else(|e| panic!("{}: {e}", table.display()));
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next().unwrap().to_owned();
            let slices = fields.next().expect("slices").parse().expect("slices");
            let rom = expand(fields.next().expect("rom"));
            // The arguments hold no quoted words (checked by the ladder's tables).
            let args = expand(fields.next().unwrap_or(""))
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            Case {
                name,
                slices,
                rom,
                args,
            }
        })
        .collect()
}

/// Where a case's reference comes from: a cached trace, or a trace binary run
/// on the case (the oracle).
#[derive(Clone)]
enum Reference {
    Cache(PathBuf),
    Oracle(PathBuf),
}

fn one(
    case: &Case,
    trace: &Path,
    reference: &Reference,
    observable_only: bool,
    scratch: &Path,
) -> Result<String, String> {
    for var in DUMP_VARS {
        if case.rom.contains(&format!("${var}")) {
            return Err(format!(
                "MISSING: set {var} (or NO_INTRO_DIR for the dumps)"
            ));
        }
    }
    let safe = safe(&case.name);
    let began = Instant::now();
    let (expected, oracle_out) = match reference {
        Reference::Cache(cache) => {
            let path = cache.join(format!("{safe}.{}.ref", case.slices));
            if !path.is_file() {
                return Err(format!("no cached reference trace {}", path.display()));
            }
            (path, None)
        }
        Reference::Oracle(binary) => {
            let path = scratch.join(format!("{safe}.oracle"));
            run_trace(binary, case, &path)?;
            (path.clone(), Some(path))
        }
    };
    let ours = scratch.join(format!("{safe}.rust"));
    run_trace(trace, case, &ours)?;
    let seconds = began.elapsed().as_secs_f64();
    let a = std::fs::read_to_string(&expected).map_err(|e| e.to_string())?;
    let b = std::fs::read_to_string(&ours).map_err(|e| e.to_string())?;
    let (a_lines, b_lines) = (a.lines().count(), b.lines().count());
    for (number, (left, right)) in a.lines().zip(b.lines()).enumerate() {
        let differs = if observable_only {
            observable(left) != observable(right)
        } else {
            left != right
        };
        if differs {
            return Err(format!(
                "line {number}: reference {left:?}
      rust      {right:?}"
            ));
        }
    }
    if a_lines != b_lines {
        return Err(format!(
            "traces differ in length: {a_lines} and {b_lines} lines"
        ));
    }
    std::fs::remove_file(&ours).ok();
    if let Some(path) = oracle_out {
        std::fs::remove_file(path).ok();
    }
    Ok(format!(
        "{}, {} slices ({seconds:.0} s)",
        if observable_only {
            "observably identical"
        } else {
            "identical"
        },
        case.slices
    ))
}

fn main() {
    let mut table = None;
    let mut cache = None;
    let mut oracle = None;
    let mut observable_only = false;
    let mut jobs = 4usize;
    let mut trace = PathBuf::from(format!("{ROOT}/target/release/famicom-trace"));
    let mut only = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cases" => table = args.next().map(PathBuf::from),
            "--cache" => cache = args.next().map(PathBuf::from),
            "--oracle" => oracle = args.next().map(PathBuf::from),
            "--observable" => observable_only = true,
            "--jobs" => jobs = args.next().unwrap().parse().unwrap(),
            "--trace" => trace = PathBuf::from(args.next().unwrap()),
            "--only" => only = args.next(),
            _ => panic!("unknown argument {arg}"),
        }
    }
    let table = table.expect("--cases TSV");
    let reference = match (cache, oracle) {
        (Some(cache), None) => Reference::Cache(cache),
        (None, Some(oracle)) => Reference::Oracle(oracle),
        _ => panic!("give one of --cache DIR and --oracle BIN"),
    };
    let mut todo = cases(&table);
    if let Some(only) = &only {
        todo.retain(|c| c.name.contains(only.as_str()));
    }
    // The longest first, so the pool does not end on one long case.
    todo.sort_by_key(|c| std::cmp::Reverse(c.slices));
    let scratch = PathBuf::from(format!("{ROOT}/external/traces"));
    std::fs::create_dir_all(&scratch).unwrap();
    let todo = Arc::new(todo);
    let next = Arc::new(AtomicUsize::new(0));
    let failed = Arc::new(Mutex::new(0usize));
    let workers: Vec<_> = (0..jobs.max(1))
        .map(|_| {
            let (todo, next, failed) = (todo.clone(), next.clone(), failed.clone());
            let (trace, reference, scratch) = (trace.clone(), reference.clone(), scratch.clone());
            std::thread::spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(case) = todo.get(i) else { break };
                match one(case, &trace, &reference, observable_only, &scratch) {
                    Ok(text) => println!("{}: {text}", case.name),
                    Err(text) => {
                        println!("{}: {text}", case.name);
                        *failed.lock().unwrap() += 1;
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let failed = *failed.lock().unwrap();
    println!(
        "{} of {} cases {} ({})",
        todo.len() - failed,
        todo.len(),
        if observable_only {
            "observably identical"
        } else {
            "identical"
        },
        table.display()
    );
    std::process::exit(i32::from(failed > 0));
}

#[cfg(test)]
mod tests {
    use super::observable;

    #[test]
    fn observable_leaves_out_the_ppu_internals_only() {
        let single = "12 cyc 357366 ins 99 pc C0DE a 01 x 02 y 03 s FD p 24 \
                      bus 1234ABCD 29781 pic 0BADF00D v 2000 t 0400 st 80 snd 55AA55AA 735";
        assert_eq!(
            observable(single),
            "12 cyc 357366 ins 99 pc C0DE a 01 x 02 y 03 s FD p 24 \
             bus 1234ABCD 29781 pic 0BADF00D snd 55AA55AA 735"
        );
        // The PlayChoice-10's Z80 has its own `t` (T-states): observable, kept.
        let pc10 = "3 z80 0 1 2 t 5000 ins 40 zbus 00 9 G cyc 1 pic 2 v 0 t 0 st 0 snd 3 4";
        assert_eq!(
            observable(pc10),
            "3 z80 0 1 2 t 5000 ins 40 zbus 00 9 G cyc 1 pic 2 snd 3 4"
        );
        // A changed v, t or status alone is not a difference; anything else is.
        assert_eq!(
            observable(&single.replace("v 2000 t 0400 st 80", "v 2001 t 0000 st 00")),
            observable(single)
        );
        assert_ne!(
            observable(&single.replace("pic 0BADF00D", "pic 0BADF00E")),
            observable(single)
        );
    }
}
