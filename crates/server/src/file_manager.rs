use chrono::{DateTime, Utc};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tokio::fs;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize)]
pub struct FileMetadata {
    pub id: String,
    pub notebook_id: String,
    pub filename: String,
    pub size_bytes: u64,
    pub uploaded_at: String,
    /// Where the file is, for reading it from a cell.
    pub path: String,
}

/// Files kept with a notebook, as `files/<notebook>/<id>_<name>`.
pub struct FileManager {
    pub base_dir: PathBuf,
}

impl FileManager {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    fn folder(&self, notebook_id: &str) -> Result<PathBuf, String> {
        // One plain name, so that it cannot lead to another folder.
        if single_name(notebook_id) {
            Ok(self.base_dir.join("files").join(notebook_id))
        } else {
            Err("Invalid notebook id".to_string())
        }
    }

    pub async fn upload_file(
        &self,
        notebook_id: &str,
        filename: &str,
        content: &[u8],
    ) -> Result<FileMetadata, String> {
        if !single_name(filename) || filename.len() > 200 {
            return Err("Invalid file name".to_string());
        }
        let folder = self.folder(notebook_id)?;
        fs::create_dir_all(&folder)
            .await
            .map_err(|e| e.to_string())?;
        let path = folder.join(format!("{}_{filename}", Uuid::new_v4()));
        fs::write(&path, content).await.map_err(|e| e.to_string())?;
        describe(notebook_id, &path)
            .await
            .ok_or_else(|| "The file was not saved".to_string())
    }

    async fn find(&self, notebook_id: &str, file_id: &str) -> Result<FileMetadata, String> {
        let files = self.list_files(notebook_id).await?;
        files
            .into_iter()
            .find(|f| f.id == file_id)
            .ok_or_else(|| "File not found".to_string())
    }

    /// The file's name and content.
    pub async fn download_file(
        &self,
        notebook_id: &str,
        file_id: &str,
    ) -> Result<(String, Vec<u8>), String> {
        let file = self.find(notebook_id, file_id).await?;
        let content = fs::read(&file.path).await.map_err(|e| e.to_string())?;
        Ok((file.filename, content))
    }

    pub async fn delete_file(&self, notebook_id: &str, file_id: &str) -> Result<(), String> {
        let file = self.find(notebook_id, file_id).await?;
        fs::remove_file(&file.path).await.map_err(|e| e.to_string())
    }

    pub async fn list_files(&self, notebook_id: &str) -> Result<Vec<FileMetadata>, String> {
        let folder = self.folder(notebook_id)?;
        if !folder.exists() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        let mut entries = fs::read_dir(&folder).await.map_err(|e| e.to_string())?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
            files.extend(describe(notebook_id, &entry.path()).await);
        }
        files.sort_by(|a, b| a.uploaded_at.cmp(&b.uploaded_at));
        Ok(files)
    }
}

fn single_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0', ':'])
}

async fn describe(notebook_id: &str, path: &Path) -> Option<FileMetadata> {
    let stored = path.file_name()?.to_string_lossy().to_string();
    let (id, filename) = stored.split_once('_')?;
    let about = fs::metadata(path).await.ok()?;
    let uploaded: DateTime<Utc> = about.modified().ok()?.into();
    Some(FileMetadata {
        id: id.to_string(),
        notebook_id: notebook_id.to_string(),
        filename: filename.to_string(),
        size_bytes: about.len(),
        uploaded_at: uploaded.to_rfc3339(),
        path: path.to_string_lossy().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_comes_back_as_it_was_sent_and_stays_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let files = FileManager::new(dir.path().to_path_buf());
        let content = [0u8, 255, 10];
        let saved = files
            .upload_file("nb", "my_data.bin", &content)
            .await
            .unwrap();
        assert_eq!(
            files.list_files("nb").await.unwrap()[0].filename,
            "my_data.bin"
        );
        let got = files.download_file("nb", &saved.id).await.unwrap();
        assert_eq!(got, ("my_data.bin".to_string(), content.to_vec()));
        assert!(files.list_files("other").await.unwrap().is_empty());
        for name in ["../x", "a/b", "..", "", "a\\b"] {
            assert!(files.upload_file("nb", name, b"").await.is_err(), "{name}");
            assert!(files.upload_file(name, "x", b"").await.is_err(), "{name}");
        }
        files.delete_file("nb", &saved.id).await.unwrap();
        assert!(files.download_file("nb", &saved.id).await.is_err());
    }
}
