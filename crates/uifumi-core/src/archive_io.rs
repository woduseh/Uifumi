use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Mutex,
};

pub(crate) fn archive_spool() -> tempfile::SpooledTempFile {
    tempfile::spooled_tempfile(4 * 1024 * 1024)
}

#[derive(Clone, Copy)]
pub(crate) enum Extraction<'a> {
    Workspace(&'a Path),
    Temporary(&'a tempfile::TempDir),
}

impl<'a> Extraction<'a> {
    pub(crate) fn path(self) -> &'a Path {
        match self {
            Self::Workspace(path) => path,
            Self::Temporary(dir) => dir.path(),
        }
    }

    // The caller has checked that a new workspace is empty. Publish its assets
    // as one directory only after every entry has passed decoding and CRC.
    pub(crate) fn stage_assets<T>(
        self,
        extract: impl FnOnce(Extraction<'_>) -> crate::Result<T>,
    ) -> crate::Result<T> {
        let Self::Workspace(root) = self else {
            return extract(self);
        };
        let stage = tempfile::Builder::new()
            .prefix(".uifumi-")
            .tempdir_in(root)?;
        let result = extract(Extraction::Temporary(&stage))?;
        let assets = stage.path().join("assets");
        if assets.try_exists()? {
            fs::rename(assets, root.join("assets"))?;
        }
        Ok(result)
    }

    pub(crate) fn write_asset(
        self,
        relative: &str,
        write: impl FnOnce(BufWriter<&File>) -> crate::Result<String>,
    ) -> crate::Result<String> {
        let dst = self.path().join(relative);
        match self {
            Self::Workspace(_) => write_atomic_asset(&dst, write),
            Self::Temporary(_) => {
                let file = File::create_new(dst)?;
                write(BufWriter::with_capacity(64 * 1024, &file))
            }
        }
    }
}

pub(crate) fn write_atomic_asset(
    dst: &Path,
    write: impl FnOnce(BufWriter<&File>) -> crate::Result<String>,
) -> crate::Result<String> {
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = tempfile::Builder::new()
        .prefix(".uifumi-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    let hash = write(BufWriter::with_capacity(64 * 1024, tmp.as_file()))?;
    tmp.persist(dst).map_err(|e| e.error)?;
    Ok(hash)
}

// All workers read the same open file even if its path is replaced during
// extraction. Only seek/read is serialized, not decoding, hashing or writes.
pub(crate) struct ArchiveFile {
    reader: Mutex<(BufReader<File>, u64)>,
    len: u64,
}

impl ArchiveFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::from_file(File::open(path)?)
    }

    pub fn from_file(mut file: File) -> io::Result<Self> {
        file.rewind()?;
        let len = file.metadata()?.len();
        Ok(Self {
            reader: Mutex::new((BufReader::new(file), 0)),
            len,
        })
    }

    pub fn cursor(&self) -> ArchiveCursor<'_> {
        ArchiveCursor {
            source: self,
            pos: 0,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ArchiveCursor<'a> {
    source: &'a ArchiveFile,
    pos: u64,
}

impl Read for ArchiveCursor<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut source = self.source.reader.lock().unwrap_or_else(|e| e.into_inner());
        let (reader, offset) = &mut *source;
        if self.pos != *offset {
            // ZIP skips the entry name and extra fields immediately after
            // reading a local header. Keep any payload already buffered.
            if self.pos > *offset && self.pos - *offset <= reader.buffer().len() as u64 {
                reader.consume((self.pos - *offset) as usize);
                *offset = self.pos;
            } else {
                *offset = reader.seek(SeekFrom::Start(self.pos))?;
            }
        }
        let n = reader.read(buf)?;
        self.pos += n as u64;
        *offset = self.pos;
        Ok(n)
    }
}

impl Seek for ArchiveCursor<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.pos = seek_position(self.pos, self.source.len, pos)?;
        Ok(self.pos)
    }
}

fn seek_position(current: u64, end: u64, pos: SeekFrom) -> io::Result<u64> {
    match pos {
        SeekFrom::Start(n) => Some(n),
        SeekFrom::Current(n) => current.checked_add_signed(n),
        SeekFrom::End(n) => end.checked_add_signed(n),
    }
    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid archive offset"))
}

// A dry run still compresses and checks every input. ZIP backpatches its
// headers, so counting writes alone would overstate the resulting file size.
#[derive(Default)]
pub(crate) struct ArchiveSize {
    pos: u64,
    len: u64,
}

impl Write for ArchiveSize {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pos = self
            .pos
            .checked_add(buf.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "archive size overflow"))?;
        self.len = self.len.max(self.pos);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for ArchiveSize {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.pos = seek_position(self.pos, self.len, pos)?;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_keep_independent_positions_on_the_same_open_archive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        let data: Vec<u8> = (0..=255).cycle().take(16_384).collect();
        std::fs::write(&path, &data).unwrap();
        let archive = ArchiveFile::open(&path).unwrap();
        let mut first = archive.cursor();
        let mut buf = [0; 16];
        first.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data[..16]);
        let mut second = first.clone();
        first.seek(SeekFrom::Current(7)).unwrap();
        first.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data[23..39]);

        std::fs::rename(&path, dir.path().join("previous")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        second.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data[16..32]);
        second.seek(SeekFrom::End(-16)).unwrap();
        second.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data[data.len() - 16..]);
        first.read_exact(&mut buf).unwrap();
        assert_eq!(buf, data[39..55]);
        assert!(first.seek(SeekFrom::Current(-56)).is_err());
        assert_eq!(first.stream_position().unwrap(), 55);
    }
}
