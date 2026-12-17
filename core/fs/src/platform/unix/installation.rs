use super::*;
#[cfg(target_os = "macos")]
use std::io::Read;
#[cfg(any(target_os = "linux", test))]
use std::io::Write;

/// The executable selected at startup. A second launcher or an external install
/// changing that binding while we download invalidates this update.
pub struct InstalledImage {
    path: PathBuf,
    live: ProcessImageAncestry,
    revision: (u64, FileStamp),
}

impl InstalledImage {
    pub fn capture(path: &Path) -> io::Result<Self> {
        let live = capture_process_image_ancestry(path)?;
        let revision = file_receipt_fields(&File::from(live.image.try_clone()?))?;
        Ok(Self {
            path: path.into(),
            live,
            revision,
        })
    }

    fn validate(&self) -> io::Result<()> {
        validate_process_image_ancestry(&self.live)?;
        if file_receipt_fields(&File::from(self.live.image.try_clone()?))? != self.revision {
            return Err(binding_changed("installed executable changed"));
        }
        Ok(())
    }

    /// Keep a complete, validated image at the launch path on both sides of
    /// the only commit syscall. A failed exchange never retires the live image.
    fn replace(
        &self,
        depth: usize,
        prepare: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        self.validate()?;
        let root = self
            .path
            .ancestors()
            .nth(depth)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let parent = root.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let binding = |image: &Self| image.live.bindings.len() - depth - 1;
        let old = &self.live.bindings[binding(self)];
        let scratch = OsString::from(format!(".axial-update-{:032x}", rand::random::<u128>()));
        rfs::mkdirat(&old.parent, &scratch, Mode::from_bits_truncate(0o700))?;
        let (stage, identity) = open_directory(&old.parent, &scratch)?;
        let directory = parent.join(&scratch);
        let mut disposable = true;
        let result = (|| {
            prepare(&directory)?;
            let mut path = directory.join(if depth == 0 { "image" } else { "Axial.app" });
            if depth != 0 {
                path.push(self.path.strip_prefix(root).unwrap());
            }
            let next = Self::capture(&path)?;
            let new = &next.live.bindings[binding(&next)];
            if directory_identity(&new.parent)? != identity
                || rfs::fstat(&next.live.image)?.st_mode & 0o111 == 0
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            next.validate()?;
            self.validate()?;
            rfs::renameat_with(
                &old.parent,
                &old.name,
                &stage,
                &new.name,
                rfs::RenameFlags::EXCHANGE,
            )?;
            disposable = false;
            if entry_observation(&stage, &new.name)? != Some((old.kind, old.identity))
                || entry_observation(&old.parent, &old.name)? != Some((new.kind, new.identity))
            {
                return Err(binding_changed(
                    "installed image exchange could not be verified",
                ));
            }
            disposable = true;
            let _ = sync_directory(&old.parent);
            Ok(())
        })();
        if disposable
            && clear_directory_children(&stage, &[]).is_ok()
            && matches!(
                directory_binding_state(&old.parent, &scratch, identity),
                Ok(BindingState::Exact)
            )
        {
            let _ = rfs::unlinkat(&old.parent, &scratch, AtFlags::REMOVEDIR);
        }
        result
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn replace_executable(&self, bytes: &[u8]) -> io::Result<()> {
        self.replace(0, |directory| {
            let mut file = File::create_new(directory.join("image"))?;
            file.write_all(bytes)?;
            make_file_executable(&file)?;
            file.sync_all()
        })
    }

    #[cfg(target_os = "macos")]
    pub fn replace_bundle(
        &self,
        bytes: &[u8],
        verify: impl FnOnce(&Path) -> bool,
    ) -> io::Result<()> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        if !self.path.ends_with("Contents/MacOS/axial-desktop")
            || self.path.ancestors().nth(3).and_then(Path::extension) != Some(OsStr::new("app"))
        {
            return Err(invalid());
        }
        self.replace(3, |directory| {
            const LIMIT: u64 = 1024 * 1024 * 1024;
            let decoder = flate2::read::GzDecoder::new(bytes).take(LIMIT + 1);
            let mut archive = tar::Archive::new(decoder);
            for (index, entry) in archive.entries()?.raw(true).enumerate() {
                let mut entry = entry?;
                let kind = entry.header().entry_type();
                if index >= 4096
                    || !(kind.is_dir() || kind.is_file())
                    || !entry.path()?.starts_with("Axial.app")
                    || !entry.unpack_in(directory)?
                {
                    return Err(invalid());
                }
            }
            // Read the gzip trailer, too. A truncated stream can still contain
            // the tar end marker and an otherwise complete bundle.
            let mut decoder = archive.into_inner();
            io::copy(&mut decoder, &mut io::sink())?;
            if decoder.limit() == 0 || !verify(&directory.join("Axial.app")) {
                return Err(invalid());
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn replacement_is_atomic_across_refusal_success_and_external_install() {
        let directory = crate::test_tempdir().unwrap();
        let path = directory.path().join("launcher");
        fs::write(&path, "original").unwrap();
        let image = InstalledImage::capture(&path).unwrap();
        let refused = image.replace(0, |stage| {
            fs::write(stage.join("image"), "incomplete")?;
            Err(io::ErrorKind::Interrupted.into())
        });
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let retained = File::open(&path).unwrap();
        image.replace_executable(b"updated").unwrap();
        let mut old = [0; 8];
        retained.read_exact_at(&mut old, 0).unwrap();
        assert_eq!(&old, b"original");
        assert!(image.replace_executable(b"stale").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"updated");
        let current = InstalledImage::capture(&path).unwrap();
        let displaced = current.replace(0, |stage| {
            fs::write(stage.join("image"), b"staged")?;
            make_file_executable(&File::open(stage.join("image"))?)?;
            fs::write(stage.join("other"), b"external")?;
            fs::rename(stage.join("other"), &path)
        });
        assert!(displaced.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn bundle_requires_complete_archive_validation_before_exchange() {
    use flate2::{Compression, write::GzEncoder};
    use std::fs;
    let root = crate::test_tempdir().unwrap();
    let app = root.path().join("Renamed.app");
    let relative = "Contents/MacOS/axial-desktop";
    let executable = app.join(relative);
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::write(&executable, "installed").unwrap();
    let image = InstalledImage::capture(&executable).unwrap();
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_ustar();
    header.set_mode(0o755);
    header.set_size(4);
    archive
        .append_data(
            &mut header,
            format!("Axial.app/{relative}"),
            b"next".as_slice(),
        )
        .unwrap();
    let bytes = archive.into_inner().unwrap().finish().unwrap();
    assert!(
        image
            .replace_bundle(&bytes[..bytes.len() - 4], |_| panic!(
                "truncated stream reached validation"
            ))
            .is_err()
    );
    assert!(image.replace_bundle(&bytes, |_| false).is_err());
    assert_eq!(fs::read(&executable).unwrap(), b"installed");
    image
        .replace_bundle(&bytes, |bundle| {
            fs::read(bundle.join(relative)).unwrap() == b"next"
        })
        .unwrap();
    assert_eq!(fs::read(&executable).unwrap(), b"next");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}
