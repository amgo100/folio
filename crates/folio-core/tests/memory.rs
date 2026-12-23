//! The memory limit bounds what evaluation allocates (SPEC §4.4, §14.3):
//! scripts that would allocate far more than the limit, through library
//! functions or through values that hold one part many times, end with a
//! limit error, and what each script makes the process hold at its peak
//! stays within a small multiple of the limit.
//!
//! Each script runs in a process of its own, the test binary started again
//! for it, so that what it measures is what that script made the process
//! hold: its peak memory, reset just before the script, over what it held
//! then. Pages of the test binary itself that the script reads for the
//! first time are file-backed and left out, and no memory the allocator
//! kept from another script hides or adds to it. The measure
//! thus depends on what the evaluator allocates, not on the build or on the
//! order of the scripts (#761).
//!
//! The file holds one test, so that nothing else runs in the processes
//! while they read their peak memory.

#![cfg(target_os = "linux")]

mod support;

use folio_core::eval::Limits;

/// The memory limit of the test: small, so that the scripts reach it fast.
const MEMORY: u64 = 32 * 1024 * 1024;

/// Evaluates `script` with the test's memory limit.
fn evaluate_script(script: &str) -> Vec<String> {
    support::evaluate(
        script,
        Limits {
            memory: MEMORY,
            ..Limits::default()
        },
    )
}

/// A field of the process's status, in bytes, as Linux reports it:
/// `VmHWM` (the peak resident memory), `VmRSS` (the resident memory now)
/// or `RssFile` (its file-backed part).
fn status(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with(field) && line[field.len()..].starts_with(':'))
        .unwrap_or_else(|| panic!("Linux reports `{field}`"));
    let kib: u64 = line[field.len() + 1..]
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .unwrap();
    kib * 1024
}

/// Runs `f` and returns what it added to the process's peak memory: the
/// peak, reset to the resident memory just before `f`, over that memory,
/// less the file-backed pages `f` made resident, such as pages of the test
/// binary's code it ran for the first time.
fn peak_growth(f: impl FnOnce()) -> u64 {
    // Writing 5 resets the peak to the resident memory now (Linux 4.0).
    std::fs::write("/proc/self/clear_refs", "5").expect("the peak can be reset");
    let resident = status("VmRSS");
    let file = status("RssFile");
    f();
    let file_growth = status("RssFile").saturating_sub(file);
    status("VmHWM")
        .saturating_sub(resident)
        .saturating_sub(file_growth)
}

/// Scripts that allocate without end, or walk exponentially large trees of
/// shared parts, each in a way the evaluator once did not count (#321).
const SCRIPTS: &[&str] = &[
    // A sum that copies a shared array (#373).
    "#let a = range(200000)\n#let b = ()\n#let i = 0\n\
     #while i < 3000 { b.push(a + ()); i += 1 }\n",
    // Extending a variable that another value shares copies it (#677).
    "#let s = \"ab\" * 1000000\n#let keep = ()\n\
     #for i in range(3000) { keep.push(s); s += \"x\" }\n",
    "#let a = range(200000)\n#let keep = ()\n\
     #for i in range(3000) { keep.push(a); a = a + (1,) }\n",
    // Library functions that copy an array.
    "#let a = range(200000)\n#let b = ()\n#let i = 0\n\
     #while i < 3000 { b.push(a.rev()); i += 1 }\n",
    "#let a = range(200000)\n#let b = ()\n#let i = 0\n\
     #while i < 3000 { b.push(a.sorted()); i += 1 }\n",
    "#let a = range(200000)\n#let b = ()\n#let i = 0\n\
     #while i < 3000 { b.push(a.slice(1)); i += 1 }\n",
    "#let a = range(200000)\n#let b = ()\n#let i = 0\n\
     #while i < 3000 { b.push(a.filter(x => true)); i += 1 }\n",
    "#let a = range(1000)\n#let i = 0\n\
     #while i < 6 { a = a.map(x => a).flatten(); i += 1 }\n",
    // Flattening an array of shared empty arrays allocates nothing, but
    // walks every one of them.
    "#let a = ()\n#let i = 0\n#while i < 60 { a = (a, a); i += 1 }\n#a.flatten().len()\n",
    // Representations of shared parts.
    "#let a = ()\n#let i = 0\n#while i < 40 { a = (a, a); i += 1 }\n#repr(a).len()\n",
    "#let a = ()\n#let i = 0\n#while i < 40 { a = (a, a); i += 1 }\n#a\n",
    "#let a = ()\n#let i = 0\n#while i < 40 { a = (a, a); i += 1 }\n#panic(a)\n",
    // Content that places content twice.
    "#let c = [x]\n#let i = 0\n#while i < 40 { c = [#c #c]; i += 1 }\n#c\n",
    "#let c = [x]\n#let i = 0\n#while i < 40 { c = [#c] + [#c]; i += 1 }\n#repr(c).len()\n",
    // Spreading an array twice.
    "#let a = (1,)\n#let i = 0\n#while i < 40 { a = (..a, ..a); i += 1 }\n",
    "#let f(..a) = a.pos()\n#let a = (1,)\n#let i = 0\n\
     #while i < 40 { a = f(..a, ..a); i += 1 }\n",
    // A formula whose nodes share one long text.
    "#let s = \"x\" * 1000000\n#let f = $#s$\n#let i = 0\n\
     #while i < 16 { f = $(#f) (#f)$; i += 1 }\n#repr(f).len()\n",
    // The same formula placed flat, so that each row hashes the text of
    // all its nodes, and never written: only setting it would take the
    // text (#374).
    "#let s = \"x\" * 1000000\n#let f = $#s$\n#let i = 0\n\
     #while i < 16 { f = $#f #f$; i += 1 }\n$#f$\n",
    "#let s = \"x\" * 1000000\n#let f = $#s$\n#let i = 0\n\
     #while i < 15 { f = $sqrt(#f) / #f$; i += 1 }\n$#f$\n",
    // Formulas that each place one long string.
    "#let s = \"x\" * 1000000\n#let i = 0\n#while i < 100000 { let f = $#s$; i += 1 }\n",
    "#let s = \"x\" * 1000000\n#let i = 0\n\
     #while i < 100000 { let f = $op(#s)$; i += 1 }\n",
    // A formula whose quantities write long digits.
    "#let d = \"1\" * 1000\n#let f = $#num(d, pm: d)$\n#let i = 0\n\
     #while i < 16 { f = $(#f) (#f)$; i += 1 }\n#repr(f).len()\n",
    // Text runs that placing content in a formula copies.
    "#let s = \"x\" * 1000000\n#let c = [#s]\n#let i = 0\n\
     #while i < 12 { c = [#c #c]; i += 1 }\n$#c$\n",
    // Content that shares one long text, which only setting it would take:
    // placed flat, in elements, in a formula and in code (#1782).
    "#let s = \"x\" * 1000000\n#let c = [#s]\n#let i = 0\n\
     #while i < 12 { c = [#c #c]; i += 1 }\n#c\n",
    "#let s = \"x\" * 1000000\n#let c = [#s]\n#let i = 0\n\
     #while i < 12 { c = [*#c* #emph[#c]]; i += 1 }\n#c\n",
    "#let s = \"x\" * 1000000\n#let c = $#s$\n#let i = 0\n\
     #while i < 12 { c = [#c #c]; i += 1 }\n#c\n",
    "#let s = \"x\" * 1000000\n#let c = raw(s)\n#let i = 0\n\
     #while i < 12 { c = [#c #c]; i += 1 }\n#c\n",
    // The same text placed by loops, sums, joins, calls and data rows.
    "#let s = \"x\" * 1000000\n#for i in range(4000) [#s]\n",
    "#let s = \"x\" * 1000000\n#let c = [#s]\n#for i in range(4000) { c }\n",
    "#let s = \"x\" * 1000000\n#((s,) * 4000).join([ ])\n",
    "#let s = \"x\" * 1000000\n#(([#s],) * 4000).sum()\n",
    "#let s = \"x\" * 1000000\n#([#s] * 4000)\n",
    "#let s = \"x\" * 1000000\n#let c = [#s]\n#let f(x) = [#x #x]\n#let i = 0\n\
     #while i < 12 { c = f(c); i += 1 }\n#c\n",
    "#let s = \"x\" * 1000000\n#let c = [#s]\n#let i = 0\n\
     #while i < 12 { c = [#shuffle(seed: 1)[+ #c\n+ #c\n]]; i += 1 }\n#c\n",
    "#let s = \"x\" * 1000000\n\
     #grid(column-tracks: (auto, auto), rows: ((s, s),) * 2000)[]\n",
    // Elements without text that hold one element many times, and a
    // formula's nodes.
    "#let c = [#[]]\n#let i = 0\n#while i < 40 { c = [*#c**#c*]; i += 1 }\n#c\n",
    "#let f = $x y$\n#let i = 0\n#while i < 8 { f = $#f #f$; i += 1 }\n\
     #let c = [#f]\n#(i = 0)\n#while i < 12 { c = [*#c* *#c*]; i += 1 }\n#c\n",
    // Copies made by `replace` and repetitions made by `product`.
    "#let s = \"a\" * 1000000\n#let b = ()\n#let i = 0\n\
     #while i < 3000 { b.push(s.replace(\"q\", \"\")); i += 1 }\n",
    "#let a = range(1000)\n#let b = (a, 1000000).product()\n",
    // Escaping, which makes a string several times longer.
    "#let s = \"\\u{1}\" * 10000000\n#let r = repr(s)\n",
    "#let d = ((\"\\u{1}\" * 10000000): 1)\n#let r = repr(d)\n",
    // Calls, which the memo tables keep.
    "#let f(x) = x\n#let i = 0\n#while i < 5000000 { let _ = f(i); i += 1 }\n",
    // Strings.
    "#let s = \"aß\"\n#let i = 0\n#while i < 40 { s = (s + s).upper(); i += 1 }\n",
];

/// The variable that tells a run of the test binary to measure one
/// script, by its index in [`checks`].
const SCRIPT: &str = "FOLIO_MEMORY_SCRIPT";

/// The variable that holds the process id of the run that started a run
/// for one script, so that a stray [`SCRIPT`] in the environment does not
/// make the test measure one script only.
const PARENT: &str = "FOLIO_MEMORY_PARENT";

/// What a script must end with.
#[derive(Copy, Clone)]
enum Ends {
    /// The memory limit, the limit on distinct calls (which stands for the
    /// memory the memo tables keep), or for a script that writes a
    /// representation, its own limit, below the memory limit.
    AtALimit,
    /// The limit on the size of a formula.
    AtTheFormulaLimit,
    /// No error.
    Fine,
}

/// Every script the test measures, with what it must end with.
fn checks() -> Vec<(&'static str, Ends)> {
    let mut out: Vec<_> = SCRIPTS.iter().map(|&s| (s, Ends::AtALimit)).collect();
    // LaTeX formulas, which copy their text each time they are read (#374).
    let text = "x".repeat(100_000);
    let tex = format!(
        "#let keep = ()\n#let i = 0\n\
         #while i < 1000 {{ keep.push($:tex \\text{{{text}}}$); i += 1 }}\n"
    );
    out.push((tex.leak(), Ends::AtALimit));
    // A formula that doubles at each step ends with the formula's own
    // limit, long before its memory would matter.
    out.push((
        "#let g(n) = if n == 0 { $x$ } else { let a = g(n - 1); $(#a) / (#a)$ }\n$#g(40)$\n",
        Ends::AtTheFormulaLimit,
    ));
    // Comparing arrays that hold one part many times compares each pair of
    // parts once.
    out.push((
        "#let a = ()\n#let b = ()\n#let i = 0\n\
         #while i < 60 { a = (a, a); b = (b, b); i += 1 }\n\
         #assert(not (a < b))\n#assert(calc.max(a, b) == a)\n#let s = (a, b).sorted()\n",
        Ends::Fine,
    ));
    // A string that a closure captured and a field's sum then copies: the
    // evaluation keeps the copies it read within the limit (#1838).
    out.push((
        "#let d = (x: \"x\" * 1000000)\n\
         #for i in range(500) { let c() = d; d.x += \"y\" }\n",
        Ends::Fine,
    ));
    out
}

/// Evaluates one script, checks how it ends, and prints what it added to
/// the process's peak anonymous memory, for the run that started this one.
fn measure(index: usize) {
    let (script, ends) = checks()[index];
    let mut errors = Vec::new();
    let growth = peak_growth(|| errors = evaluate_script(script));
    match ends {
        Ends::AtALimit => {
            let writes_repr = script.contains("repr(") || script.contains("#panic(a)");
            assert!(
                errors.iter().any(|error| {
                    error.contains("exceeded the memory limit")
                        || error.contains("different calls")
                        || (writes_repr
                            && error.contains("the representation of this value is longer than"))
                }),
                "{script}\n{errors:?}"
            );
        }
        Ends::AtTheFormulaLimit => assert!(
            errors
                .iter()
                .any(|error| error.contains("a formula holds more than")),
            "{errors:?}"
        ),
        Ends::Fine => assert!(errors.is_empty(), "{errors:?}"),
    }
    println!("folio-memory-growth {growth}");
}

#[test]
fn peak_memory_stays_within_a_multiple_of_the_limit() {
    let parent = std::os::unix::process::parent_id().to_string();
    if let Ok(index) = std::env::var(SCRIPT)
        && std::env::var(PARENT).is_ok_and(|id| id == parent)
    {
        measure(index.parse().unwrap());
        return;
    }
    for (index, (script, _)) in checks().into_iter().enumerate() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "peak_memory_stays_within_a_multiple_of_the_limit",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SCRIPT, index.to_string())
            .env(PARENT, std::process::id().to_string())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{script}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let growth: u64 = stdout
            .lines()
            .find_map(|line| line.split("folio-memory-growth ").nth(1))
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or_else(|| panic!("{script}\n{stdout}"));
        // The values are counted at least at what they take, and growing a
        // vector can leave up to as much again unused.
        assert!(
            growth <= 3 * MEMORY,
            "the peak memory grew by {} MiB, with a limit of {} MiB:\n{script}",
            growth / (1024 * 1024),
            MEMORY / (1024 * 1024)
        );
    }
}
