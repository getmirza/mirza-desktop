//! Tries the real clipboard and the real paste keys on this desktop, without a
//! dictation: puts the given text into the focused app, as the app does after one.
//!
//! Usage: focus a text field within the wait, then
//!   cargo run -p mirza-desktop --example paste_check -- "سلام دنیا" [wait_seconds]
//! It prints how the text was inserted and what is on the clipboard afterwards
//! (the old content, when the paste and the restore worked).

use std::time::Duration;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let Some(text) = arguments.next() else {
        eprintln!("usage: paste_check <text> [wait_seconds]");
        std::process::exit(2);
    };
    let wait = arguments.next().and_then(|s| s.parse().ok()).unwrap_or(3);
    std::thread::sleep(Duration::from_secs(wait));
    match mirza_desktop_lib::insert::insert_from_this_thread(&text) {
        Ok(outcome) => {
            println!("outcome: {outcome:?}");
            println!(
                "clipboard after: {:?}",
                mirza_desktop_lib::insert::clipboard_text()
            );
        }
        Err(error) => {
            eprintln!("insert failed: {}", error.0);
            std::process::exit(1);
        }
    }
}
