//! Downloads one model from the production host with the app's own downloader (pieces,
//! resume, SHA-256), into a folder of your choice.
//!
//! cargo run -p mirza-desktop-engine --example fetch_model -- <model-id> <models-folder>
//!
//! Model ids: shenava-stream-32m, koochik, koochik-plus, en-conformer-small,
//! en-conformer-medium, en-fastconformer-large.

use std::path::PathBuf;
use std::time::Instant;

use mirza_desktop_core::offline::catalog::{by_id, megabytes};
use mirza_desktop_core::offline::download::{Cancel, Downloader};
use mirza_desktop_core::offline::store::ModelStore;

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [id, root] = arguments.as_slice() else {
        eprintln!("usage: fetch_model <model-id> <models-folder>");
        std::process::exit(2);
    };
    let Some(model) = by_id(id) else {
        eprintln!("unknown model id {id}");
        std::process::exit(2);
    };
    let store = ModelStore::new(PathBuf::from(root));
    let downloader = Downloader::new().expect("http client");
    let kept = store.bytes_on_disk(model);
    println!(
        "{}: {} MB in {} files, {} bytes already here",
        model.id,
        megabytes(model.download_bytes()),
        model.files.len(),
        kept
    );
    let started = Instant::now();
    let mut shown = -1i32;
    let result = store
        .download(&downloader, model, &Cancel::new(), &mut |fraction| {
            let percent = (fraction * 100.0) as i32;
            if percent / 10 != shown / 10 {
                shown = percent;
                println!("  {percent}%");
            }
        })
        .await;
    match result {
        Ok(()) => println!(
            "done in {:.1} s; ready={} verify={:?} folder={}",
            started.elapsed().as_secs_f32(),
            store.is_ready(model),
            store.verify(model),
            store.dir(model).display()
        ),
        Err(error) => {
            eprintln!("failed: {} ({})", error.code(), error.detail());
            std::process::exit(1);
        }
    }
}
