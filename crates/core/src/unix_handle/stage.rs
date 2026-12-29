//! Unlink a checked entry only after it is in a private directory on the same filesystem.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::PathBuf;

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, RenameFlags, Stat};
use rustix::io::Errno;

use super::{
    DIRECTORY, Directory, Identity, Kind, NO_FOLLOW, PRIVATE_DIRECTORY, kind_of, private_mode, sys,
};

const PREFIX: &str = ".desilt-pending-";

pub(super) struct Staged<'run> {
    parent: &'run Directory,
    name: &'run str,
    slot: String,
    id: Identity,
    entry: Identity,
    fd: OwnedFd,
}

impl<'run> Staged<'run> {
    pub(super) fn move_entry(
        parent: &'run Directory,
        name: &'run str,
        expected: Identity,
        kind: Kind,
        before: &dyn Fn(&Stat) -> io::Result<()>,
    ) -> io::Result<Self> {
        super::check_name(name)?;
        let mut stage = Self::create_with(parent, name, expected, &|| {
            let nonce = RandomState::new().build_hasher().finish();
            format!("{PREFIX}{nonce:016x}")
        })?;
        parent.verify()?;
        let named = fs::statat(&parent.0.fd, name, NO_FOLLOW)?;
        if Identity::of(&named) != expected || kind_of(&named) != kind {
            return Err(io::ErrorKind::NotFound.into());
        }
        before(&named)?;
        fs::renameat_with(&parent.0.fd, name, &stage.fd, name, RenameFlags::NOREPLACE)?;
        let verified = fs::statat(&stage.fd, name, NO_FOLLOW)
            .map_err(io::Error::from)
            .and_then(|moved| {
                // A replacement made before the move must go back, but a later one must stay untouched.
                stage.entry = Identity::of(&moved);
                if stage.entry != expected || kind_of(&moved) != kind {
                    return Err(io::ErrorKind::NotFound.into());
                }
                parent.verify()
            });
        match verified {
            Ok(()) => Ok(stage),
            Err(error) => Err(stage.rollback(error)),
        }
    }

    pub(super) fn create_with(
        parent: &'run Directory,
        name: &'run str,
        entry: Identity,
        next_slot: &dyn Fn() -> String,
    ) -> io::Result<Self> {
        parent.verify()?;
        let metadata = fs::fstat(&parent.0.fd)?;
        let mode = Mode::from_raw_mode(metadata.st_mode);
        let owner_is_trusted = metadata.st_uid == sys::effective_user() || metadata.st_uid == 0;
        let others_can_rename =
            mode.intersects(Mode::WGRP | Mode::WOTH) && !mode.contains(Mode::SVTX);
        if !owner_is_trusted || others_can_rename {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        for _ in 0..16 {
            let slot = next_slot();
            super::check_name(&slot)?;
            match fs::mkdirat(&parent.0.fd, slot.as_str(), PRIVATE_DIRECTORY) {
                Ok(()) => {
                    let fd = fs::openat(&parent.0.fd, slot.as_str(), DIRECTORY, Mode::empty())?;
                    let stat = fs::fstat(&fd)?;
                    let id = Self::slot_identity(&stat, parent.0.id.volume)?;
                    return Ok(Self {
                        parent,
                        name,
                        slot,
                        id,
                        entry,
                        fd,
                    });
                }
                Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    pub(super) fn slot_identity(stat: &Stat, volume: u64) -> io::Result<Identity> {
        let id = Identity::of(stat);
        if !private_mode(stat) || volume != id.volume {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(id)
    }

    pub(super) fn fd(&self) -> &OwnedFd {
        &self.fd
    }

    pub(super) fn rename_to(&self, parent: &Directory, name: &str) -> io::Result<()> {
        fs::renameat_with(
            &self.fd,
            self.name,
            &parent.0.fd,
            name,
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    }

    pub(super) fn finish(self, result: io::Result<()>) -> io::Result<()> {
        result.map_err(|error| self.rollback(error))
    }

    pub(super) fn rollback(&self, cause: io::Error) -> io::Error {
        let current = fs::statat(&self.fd, self.name, NO_FOLLOW);
        if !current.is_ok_and(|stat| Identity::of(&stat) == self.entry) {
            return io::Error::other(format!(
                "{cause}. Could not verify the staged entry for rollback."
            ));
        }
        match fs::renameat_with(
            &self.fd,
            self.name,
            &self.parent.0.fd,
            self.name,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => cause,
            Err(error) => {
                let failed = format!("{cause}. Could not return the staged entry ({error}).");
                match self.kept_path() {
                    Some(path) => io::Error::other(format!("{failed} Kept at {}", path.display())),
                    None => io::Error::other(format!("{failed} Could not verify its location.")),
                }
            }
        }
    }

    fn kept_path(&self) -> Option<PathBuf> {
        let slot = sys::opened_path(&self.fd).ok()?;
        let path = slot.join(self.name);
        if !path.is_absolute() || path.to_str()?.contains(char::is_control) {
            return None;
        }
        let directory = fs::statat(fs::CWD, &slot, NO_FOLLOW).ok()?;
        let kept = fs::statat(fs::CWD, &path, NO_FOLLOW).ok()?;
        (Identity::of(&directory) == self.id && Identity::of(&kept) == self.entry).then_some(path)
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        let named = fs::statat(&self.parent.0.fd, self.slot.as_str(), NO_FOLLOW);
        if named
            .is_ok_and(|stat| Identity::of(&stat) == self.id && kind_of(&stat) == Kind::Directory)
        {
            // An entry whose rollback collided stays in the slot under its original name.
            fs::unlinkat(&self.parent.0.fd, self.slot.as_str(), AtFlags::REMOVEDIR).ok();
        }
    }
}
