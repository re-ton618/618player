//! A setting that is yes or no, kept as a file of two lines: a header that
//! says what the file is, then `key=word`, the word being one of two.

use std::fs;
use std::path::Path;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// How the file of one yes-or-no setting is written.
pub(crate) struct YesOrNo {
    /// The file's first line.
    pub(crate) header: &'static str,
    /// What the second line begins with, before its `=`.
    pub(crate) key: &'static str,
    /// The word after the `=` for yes.
    pub(crate) yes: &'static str,
    /// The word after the `=` for no.
    pub(crate) no: &'static str,
    /// What the setting is called when a file says it is something else.
    pub(crate) called: &'static str,
}

impl YesOrNo {
    /// The setting the file at `path` holds; none when there is no file.
    pub(crate) fn load_from(&self, path: &Path) -> StoreResult<Option<bool>> {
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        self.parse(&contents).map(Some)
    }

    /// The setting `contents` say.
    pub(crate) fn parse(&self, contents: &str) -> StoreResult<bool> {
        let mut lines = contents.lines();
        if lines.next() != Some(self.header) {
            return Err(format!("unknown {} header", self.called).into());
        }
        let word = lines
            .next()
            .and_then(|line| line.strip_prefix(self.key)?.strip_prefix('='));
        match word {
            Some(word) if word == self.yes => Ok(true),
            Some(word) if word == self.no => Ok(false),
            _ => Err(format!("missing {} line", self.key).into()),
        }
    }

    /// Keeps `yes` in the file at `path`, and its folder if it has none.
    pub(crate) fn save_to(&self, path: &Path, yes: bool) -> StoreResult<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let word = if yes { self.yes } else { self.no };
        fs::write(path, format!("{}\n{}={word}\n", self.header, self.key))?;
        Ok(())
    }
}
