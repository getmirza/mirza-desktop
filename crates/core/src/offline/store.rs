//! The model files on this machine: where they are, whether a model is complete, how
//! much of a stopped download is kept, the download of a whole model, and deleting.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::catalog::{ModelSpec, ALL};
use super::download::{
    has_valid_file, part_path, sha256_file, unchecked_path, Cancel, DownloadError, Downloader,
};

#[derive(Debug, Clone)]
pub struct ModelStore {
    root: PathBuf,
}

fn length(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
}

impl ModelStore {
    /// `root` is the app's models directory; every model has its own folder in it.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn dir(&self, model: &ModelSpec) -> PathBuf {
        self.root.join(model.dir)
    }

    /// True when every file of `model` is here with its full size. The content was
    /// checked against its hash when it was downloaded, and a file gets its real name only
    /// after that check.
    pub fn is_ready(&self, model: &ModelSpec) -> bool {
        let dir = self.dir(model);
        model
            .files
            .iter()
            .all(|file| length(&dir.join(file.name)) == Some(file.bytes))
    }

    /// How much of `model` is here, finished files and half-downloaded ones, by size (no
    /// hashing): what a stopped download has kept.
    pub fn bytes_on_disk(&self, model: &ModelSpec) -> u64 {
        let dir = self.dir(model);
        model
            .files
            .iter()
            .map(|file| {
                let dest = dir.join(file.name);
                let unchecked = unchecked_path(&dest);
                let part = part_path(&unchecked);
                [dest, unchecked, part]
                    .iter()
                    .find_map(|path| length(path))
                    .unwrap_or(0)
                    .min(file.bytes)
            })
            .sum()
    }

    /// Checks every file of `model` against its hash; the error is the name of the first
    /// file that is missing or damaged. Reads the whole model: call it off the async
    /// threads, and only before loading the model into the engine, which ends the process
    /// when it is given a damaged file.
    pub fn verify(&self, model: &ModelSpec) -> Result<(), &'static str> {
        let dir = self.dir(model);
        for file in model.files {
            let path = dir.join(file.name);
            let right = length(&path) == Some(file.bytes)
                && sha256_file(&path).is_ok_and(|found| found == file.sha256);
            if !right {
                return Err(file.name);
            }
        }
        Ok(())
    }

    /// Removes one file of `model`, so the model is no longer ready and its download
    /// fetches that file again.
    pub fn discard_file(&self, model: &ModelSpec, name: &str) {
        let _ = fs::remove_file(self.dir(model).join(name));
    }

    /// Removes the model's folder with everything in it. A folder that is not there is fine.
    pub fn delete(&self, model: &ModelSpec) -> io::Result<()> {
        match fs::remove_dir_all(self.dir(model)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Removes every model. Every folder is tried; the first failure is returned.
    pub fn delete_all(&self) -> io::Result<()> {
        let mut result = Ok(());
        for model in ALL {
            let deleted = self.delete(model);
            if result.is_ok() {
                result = deleted;
            }
        }
        result
    }

    /// Downloads what is missing of `model`: the files in catalog order, each checked
    /// against its hash. A file that is already here and right is not fetched again.
    /// `on_progress` gets 0..1 over the whole model, weighted by size.
    pub async fn download(
        &self,
        downloader: &Downloader,
        model: &ModelSpec,
        cancel: &Cancel,
        on_progress: &mut (dyn FnMut(f32) + Send),
    ) -> Result<(), DownloadError> {
        let dir = self.dir(model);
        fs::create_dir_all(&dir).map_err(|e| DownloadError::Disk(e.to_string()))?;
        let all = model.download_bytes().max(1) as f32;
        let mut done = 0u64;
        for file in model.files {
            let dest = dir.join(file.name);
            if !has_valid_file(&dest, file.bytes, file.sha256).await {
                let before = done as f32;
                downloader
                    .download_verified(
                        &model.url_at(&downloader.models_base_url, file),
                        &dest,
                        file.sha256,
                        cancel,
                        &mut |fraction| {
                            let within = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                            on_progress((before + within * file.bytes as f32) / all);
                        },
                    )
                    .await?;
            }
            done += file.bytes;
            on_progress(done as f32 / all);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offline::catalog::by_id;

    fn write_all_files(store: &ModelStore, model: &ModelSpec) {
        let dir = store.dir(model);
        fs::create_dir_all(&dir).unwrap();
        for file in model.files {
            let handle = fs::File::create(dir.join(file.name)).unwrap();
            handle.set_len(file.bytes).unwrap();
        }
    }

    #[test]
    fn a_model_is_ready_only_with_every_file_at_its_full_size() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        let model = by_id("shenava-stream-32m").unwrap();
        assert!(!store.is_ready(model));
        assert_eq!(store.bytes_on_disk(model), 0);
        write_all_files(&store, model);
        assert!(store.is_ready(model));
        assert_eq!(store.bytes_on_disk(model), model.download_bytes());
        // A file cut short (a full disk, a crash) is not a ready model.
        let encoder = store.dir(model).join("encoder.onnx");
        fs::File::create(&encoder).unwrap().set_len(1000).unwrap();
        assert!(!store.is_ready(model));
        fs::remove_file(&encoder).unwrap();
        assert!(!store.is_ready(model));
        // The other models are untouched by this one.
        assert!(!store.is_ready(by_id("koochik").unwrap()));
    }

    #[test]
    fn a_file_damaged_on_disk_is_found_before_the_engine_sees_it() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        // The real catalog entry with files of the right size and the wrong content.
        let model = by_id("shenava-stream-32m").unwrap();
        write_all_files(&store, model);
        assert!(store.is_ready(model));
        assert_eq!(store.verify(model), Err("tokens.txt"));
        store.discard_file(model, "tokens.txt");
        assert!(!store.is_ready(model));
        assert_eq!(store.bytes_on_disk(model), model.download_bytes() - 11_862);
    }

    #[test]
    fn a_stopped_download_counts_what_it_kept() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        let model = by_id("koochik").unwrap();
        let dir = store.dir(model);
        fs::create_dir_all(&dir).unwrap();
        fs::File::create(dir.join("tokens.txt"))
            .unwrap()
            .set_len(12_236)
            .unwrap();
        fs::File::create(dir.join("model.onnx.unchecked.part"))
            .unwrap()
            .set_len(8_000_000)
            .unwrap();
        assert_eq!(store.bytes_on_disk(model), 8_012_236);
        assert!(!store.is_ready(model));
    }

    #[test]
    fn deleting_one_model_keeps_the_others_and_deleting_all_removes_each() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        let (light, balanced) = (
            by_id("shenava-stream-32m").unwrap(),
            by_id("koochik").unwrap(),
        );
        write_all_files(&store, light);
        write_all_files(&store, balanced);
        store.delete(light).unwrap();
        assert!(!store.is_ready(light));
        assert!(store.is_ready(balanced));
        // Deleting what is not there is not an error.
        store.delete(light).unwrap();
        store.delete_all().unwrap();
        assert!(!store.is_ready(balanced));
        assert_eq!(store.bytes_on_disk(balanced), 0);
    }
}
