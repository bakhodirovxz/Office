//! Test-only stand-in for `docs-diff` / `sheets-diff` (tests/history.rs copies it to `<dir>/docs-diff`). The first file's text picks the
//! behaviour: ALLOC (asks for 2 GB), SLEEP (hangs), FAIL (exit 2 with a message), BIG (17 MB of output); anything else prints a small result (with one `changes` entry when the files differ) and exits 1 (0 when
//! the files are equal).
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    // `coedit-apply <base> ...` (the headless apply) is read from its base file
    let text = std::fs::read(&a[usize::from(a[0] == "coedit-apply")]).unwrap_or_default();
    let has = |w: &str| text.windows(w.len()).any(|x| x == w.as_bytes());
    if has("ALLOC") {
        // far past the test's memory cap; the OS refuses it and the tool aborts (a pass through means the cap is not enforced)
        let v = vec![1u8; 2 << 30];
        println!("{}", std::hint::black_box(v).len());
    } else if has("SLEEP") {
        std::thread::sleep(std::time::Duration::from_secs(60));
    } else if has("FAIL") {
        eprintln!("fake-diff: not a valid document");
        std::process::exit(2);
    } else if has("BIG") {
        let _ = std::io::stdout().write_all(&vec![b' '; 17 << 20]);
    } else {
        let b = std::fs::read(&a[1]).unwrap_or_default();
        println!(
            "{{\"tool\":\"fake-diff\",\"schema\":1,\"same\":{},\"a_len\":{},\"changes\":{}}}",
            text == b,
            text.len(),
            // one docs-diff change when the files differ, so a panel has something to draw
            if text == b {
                "[]"
            } else {
                "[{\"op\":\"insert\",\"text\":\"fake-diff change\"}]"
            }
        );
        std::process::exit(if text == b { 0 } else { 1 });
    }
}
