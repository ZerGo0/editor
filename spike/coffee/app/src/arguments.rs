use crate::bench::Bench;
use std::path::{Path, PathBuf};
use std::{env, io};

pub struct Arguments {
    pub bench: Option<Bench>,
    pub folder: PathBuf,
    pub file: Option<PathBuf>,
}

impl Arguments {
    pub fn read() -> io::Result<Self> {
        let mut folder = None;
        let mut file = None;
        let mut bench = None;
        let mut arguments = env::args_os().skip(1);
        while let Some(argument) = arguments.next() {
            if argument == "--bench" {
                let mut value = || arguments.next().ok_or(io::ErrorKind::InvalidInput);
                bench = Some(Bench { name: value()?.to_string_lossy().into_owned(), out: value()?.into() });
                continue;
            }
            let path = Path::new(&argument).canonicalize()?;
            if path.is_dir() {
                folder = Some(path);
            } else {
                file = Some(path);
            }
        }
        let beside = || file.as_deref().and_then(Path::parent).map(Path::to_owned);
        let folder = match folder.or_else(beside) {
            Some(folder) => folder,
            None => env::home_dir().ok_or(io::ErrorKind::NotFound)?,
        };
        Ok(Self { bench, folder, file })
    }

    pub fn folder_name(&self) -> String {
        self.folder.file_name().unwrap_or(self.folder.as_os_str()).to_string_lossy().into_owned()
    }
}
