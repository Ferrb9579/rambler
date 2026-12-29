use std::path::PathBuf;

use anyhow::{Result, bail};

use super::config::{CLEANER_MODEL_FILENAME, CLEANER_TOKENIZER_FILENAME};

const MODEL_DIR: &str = "assets/models";

fn candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    // `cargo run` starts at the project root. A copied target binary can also
    // find the project assets by walking upward from its own path.
    if let Ok(executable) = std::env::current_exe() {
        for parent in executable.ancestors() {
            candidates.push(parent.join(MODEL_DIR));
        }
    }
    if let Ok(current_dir) = std::env::current_dir() {
        candidates.push(current_dir.join(MODEL_DIR));
    }
    // A binary installed outside the project keeps its files with the user's.
    candidates.extend(user_models_dir());
    candidates
}

fn user_models_dir() -> Option<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let directory = if cfg!(windows) {
        absolute("LOCALAPPDATA")?.join("Rambler")
    } else if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support/Rambler")
    } else {
        absolute("XDG_DATA_HOME")
            .or_else(|| Some(absolute("HOME")?.join(".local/share")))?
            .join("rambler")
    };
    Some(directory.join("models"))
}

/// The directory for models, vocabulary, and settings. Creates the per-user one
/// when Rambler runs outside its project directory.
pub fn locate_assets_dir() -> Result<PathBuf> {
    let candidates = candidates();
    if let Some(directory) = candidates.iter().find(|candidate| candidate.is_dir()) {
        return Ok(directory.clone());
    }
    if let Some(directory) = user_models_dir()
        && std::fs::create_dir_all(&directory).is_ok()
    {
        return Ok(directory);
    }

    let searched = candidates
        .iter()
        .map(|path| format!("  {}", path.display()))
        .collect::<Vec<_>>()
        .join("\n");
    bail!("The assets/models directory is missing. Searched:\n{searched}")
}

pub fn resolve_assets_dir() -> Result<PathBuf> {
    let candidates = candidates();

    for candidate in &candidates {
        if candidate.join(CLEANER_MODEL_FILENAME).is_file()
            && candidate.join(CLEANER_TOKENIZER_FILENAME).is_file()
        {
            return Ok(candidate.clone());
        }
    }

    let searched = candidates
        .iter()
        .map(|path| format!("  {}", path.display()))
        .collect::<Vec<_>>()
        .join("\n");
    bail!(
        "Local cleaner assets are missing. Put {CLEANER_MODEL_FILENAME} and \
         {CLEANER_TOKENIZER_FILENAME} in assets/models/, or use Settings > Download \
         missing. Searched:\n{searched}"
    )
}
